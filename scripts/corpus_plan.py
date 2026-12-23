#!/usr/bin/env python3
"""Plans a public corpus sweep: reads corpus/public.toml, checks each repository's licence,
lists its CAD files and groups them into chunks, one per matrix job of the workflow.

  corpus_plan.py --corpus corpus/public.toml --out plan.json [--sources a/b,c/d] [--step true]

  corpus_plan.py --daily corpus/daily.toml [--previous plan.json] --out plan.json

With --daily, plans the fixed selection of the daily check instead of every file: --previous, the
plan of the last green run, is used again as it is while the settings it was made from are the
same, so both runs convert the same files at the same commits.

Needs the `gh` CLI (GH_TOKEN) and git. Writes `plan.json`; with GITHUB_OUTPUT set, also writes
`matrix` (a GitHub matrix object) and `chunks` (their count).
"""
import argparse
import fnmatch
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import tomllib

BIG_BYTES = 40 * 1024 * 1024
GROUP = 20
MAX_CHUNKS = 256
# A chunk is checked out on one runner, which has about 14 GB free; stay well within it.
CHUNK_BYTES = 1500 * 1024 * 1024
STEP_GLOBS = ("*.step", "*.stp")


def gh_api(path, jq=None):
    cmd = ["gh", "api", path]
    if jq:
        cmd += ["--jq", jq]
    done = subprocess.run(cmd, capture_output=True, text=True)
    if done.returncode != 0:
        raise RuntimeError(done.stderr.strip() or done.stdout.strip())
    return done.stdout.strip()


def matches(path, patterns):
    lower = path.lower()
    return any(fnmatch.fnmatchcase(lower, p.lower()) for p in patterns)


def list_tree(repo, sha):
    """(path, size) for every file at `sha`; sizes are None when the tree is too big for the API."""
    tree = json.loads(gh_api(f"repos/{repo}/git/trees/{sha}?recursive=1"))
    if not tree.get("truncated"):
        return [(e["path"], e.get("size")) for e in tree["tree"] if e["type"] == "blob"]
    with tempfile.TemporaryDirectory() as tmp:
        run = lambda *a: subprocess.run(["git", "-C", tmp, *a], check=True, capture_output=True, text=True)
        run("init", "-q")
        run("remote", "add", "origin", f"https://github.com/{repo}")
        run("fetch", "-q", "--depth", "1", "--filter=blob:none", "origin", sha)
        out = run("ls-tree", "-r", "-z", "--name-only", sha).stdout
    return [(p, None) for p in out.split("\0") if p]


def file_id(index, path):
    base = os.path.basename(path)
    safe = "".join(c if c.isalnum() or c in "._-" else "_" for c in base)[:60]
    return f"{index:05d}-{safe}"


def chunk_files(files):
    """Big files alone, small files in groups, never more than MAX_CHUNKS."""
    big = [f for f in files if f["size"] > BIG_BYTES or f["path"].lower().endswith(".f3z")]
    small = [f for f in files if f not in big]
    chunks = [[f] for f in big]
    by_repo = {}
    for f in small:
        by_repo.setdefault(f["source"], []).append(f)
    group = GROUP
    while True:
        smalls = []
        for repo_files in by_repo.values():
            current, total = [], 0
            for f in repo_files:
                if current and (len(current) >= group or total + f["size"] > CHUNK_BYTES):
                    smalls.append(current)
                    current, total = [], 0
                current.append(f)
                total += f["size"]
            if current:
                smalls.append(current)
        if len(chunks) + len(smalls) <= MAX_CHUNKS or group > 10000:
            break
        group *= 2
    chunks += smalls
    if len(chunks) > MAX_CHUNKS:
        # Even whole repositories at a time do not fit: pack by size, heaviest first.
        flat = sorted((f for c in chunks for f in c), key=lambda f: -f["size"])
        bins = [[] for _ in range(MAX_CHUNKS)]
        for f in flat:
            min(bins, key=lambda b: sum(x["size"] for x in b)).append(f)
        chunks = [b for b in bins if b]
    return chunks


def choose(files, wanted, largest):
    """`largest` biggest files, then the biggest left in each source in turn, up to `wanted`."""
    ranked = sorted(files, key=lambda f: (-f["size"], f["source"], f["path"]))
    chosen, rest = ranked[:min(largest, wanted)], ranked[min(largest, wanted):]
    by_source = {}
    for f in rest:
        by_source.setdefault(f["source"], []).append(f)
    while len(chosen) < wanted and any(by_source.values()):
        for source in sorted(by_source):
            if by_source[source] and len(chosen) < wanted:
                chosen.append(by_source[source].pop(0))
    return chosen


def part_files(assembly, listing, globs):
    """Paths in the assembly's folder, or below it, that match: the parts it may read."""
    folder = os.path.dirname(assembly["path"])
    prefix = folder + "/" if folder else ""
    return [path for path, _ in listing
            if path.startswith(prefix) and path != assembly["path"] and matches(path, globs)]


def pack(files, count):
    """`files` in as few chunks of at most `count` as they need, the big ones spread out."""
    bins = [[] for _ in range((len(files) + count - 1) // count)]
    for f in sorted(files, key=lambda f: (-f["size"], f["source"], f["path"])):
        open_bins = [b for b in bins if len(b) < count]
        min(open_bins, key=lambda b: (sum(x["size"] for x in b), len(b))).append(f)
    return bins


def daily_chunks(files, settings):
    limit = settings["light_mb"] * 1024 * 1024
    heavy = [f for f in files if f["size"] > limit or not f["size_known"]]
    light = [f for f in files if f not in heavy]
    groups = [(b, False) for b in pack(heavy, settings["heavy_files"])]
    groups += [(b, True) for b in pack(light, settings["light_files"])]
    return [{"chunk": f"{n:03d}", "label": f"({len(b)} {'small' if parallel else 'large'} files)",
             "parallel": parallel, "files": b} for n, (b, parallel) in enumerate(groups, 1)]


def licence_changed(src):
    """Why a source may no longer be used, or None."""
    actual = gh_api(f"repos/{src['repo']}/license", ".license.spdx_id")
    if actual != src["license"]:
        return f"licence is {actual or 'none'}, listed as {src['license']}"
    return None


def plan_daily(corpus, settings, previous=None):
    """The daily check's plan. Raises RuntimeError when a source can't be listed: a choice made
    without it would quietly check less from then on."""
    text = json.dumps([corpus, settings], sort_keys=True)
    selection = hashlib.sha256(text.encode()).hexdigest()
    previous = previous or {}
    if previous.get("selection") == selection:
        plan = previous
        for src in corpus["source"]:
            try:
                reason = licence_changed(src)
            except RuntimeError as err:
                # The files were chosen under the listed licence: a failed look doesn't drop them.
                print(f"::warning::could not check the licence of {src['repo']}: {str(err)[:200]}")
                continue
            if reason:
                for entry in plan["sources"]:
                    if entry["repo"] == src["repo"]:
                        entry.update(status="skipped", reason=reason)
                for chunk in plan["chunks"]:
                    chunk["files"] = [f for f in chunk["files"] if f["source"] != src["repo"]]
        plan["chunks"] = [c for c in plan["chunks"] if c["files"]]
        plan["files"] = sum(len(c["files"]) for c in plan["chunks"])
        return plan

    pinned = {s["repo"]: s["sha"] for s in previous.get("sources", []) if s.get("sha")}
    sources, listings, candidates = [], {}, []
    for src in corpus["source"]:
        repo = src["repo"]
        entry = {"repo": repo, "license": src["license"], "status": "planned", "reason": None,
                 "sha": None, "files": 0, "bytes": 0}
        sources.append(entry)
        reason = licence_changed(src)
        if reason:
            entry.update(status="skipped", reason=reason)
            continue
        sha = pinned.get(repo)
        if not sha:
            branch = gh_api(f"repos/{repo}", ".default_branch")
            sha = gh_api(f"repos/{repo}/commits/{branch}", ".sha")
        entry["sha"] = sha
        listings[repo] = [(p, size) for p, size in list_tree(repo, sha)
                          if not matches(p, src.get("exclude", []))]
        presets = src.get("file_presets", {})
        for path, size in listings[repo]:
            if "globs" in src and not matches(path, src["globs"]):
                continue
            preset = next((p for g, p in presets.items() if matches(path, [g])), "standard")
            candidates.append({"source": repo, "path": path, "size": size or 0,
                               "size_known": size is not None, "preset": preset, "sha": sha})

    files, formats, taken = [], [], set()
    for fmt in settings["format"]:
        found = [f for f in candidates
                 if matches(f["path"], fmt["globs"]) and (f["source"], f["path"]) not in taken]
        chosen = choose(found, fmt["files"], fmt["largest"])
        for f in chosen:
            taken.add((f["source"], f["path"]))
            if fmt.get("with"):
                f["with"] = part_files(f, listings[f["source"]], fmt["with"])
        files += chosen
        formats.append({"name": fmt["name"], "wanted": fmt["files"], "files": len(chosen)})
    for i, f in enumerate(files, 1):
        f["id"] = file_id(i, f["path"])
        entry = next(s for s in sources if s["repo"] == f["source"])
        entry["files"] += 1
        entry["bytes"] += f["size"]
    return {"selection": selection, "sources": sources, "formats": formats,
            "chunks": daily_chunks(files, settings), "files": len(files)}


def write_plan(plan, path):
    sources, chunks = plan["sources"], plan["chunks"]
    with open(path, "w") as f:
        json.dump(plan, f, indent=1)
    for s in sources:
        print(f"{s['repo']}: {s['status']} {s['reason'] or ''} {s['files']} files, {s['bytes'] / 1e6:.0f} MB")
    print(f"{plan['files']} files in {len(chunks)} chunks")

    out = os.environ.get("GITHUB_OUTPUT")
    if out:
        matrix = {"include": [{"chunk": c["chunk"], "label": c["label"]} for c in chunks]}
        with open(out, "a") as f:
            f.write(f"matrix={json.dumps(matrix)}\nchunks={len(chunks)}\n")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--corpus", default="corpus/public.toml")
    ap.add_argument("--out", default="plan.json")
    ap.add_argument("--sources", default="")
    ap.add_argument("--step", default="true")
    ap.add_argument("--preset", default="standard")
    ap.add_argument("--daily", help="plan the fixed selection this file describes")
    ap.add_argument("--previous", help="with --daily: the plan of the last green run, if any")
    args = ap.parse_args()

    with open(args.corpus, "rb") as f:
        corpus = tomllib.load(f)
    if args.daily:
        with open(args.daily, "rb") as f:
            settings = tomllib.load(f)
        previous = None
        if args.previous and os.path.exists(args.previous):
            with open(args.previous) as f:
                previous = json.load(f)
        plan = plan_daily(corpus, settings, previous)
        empty = [f["name"] for f in plan["formats"] if not f["files"]]
        if empty:
            print(f"::notice::no file of these formats in the listed sources: {', '.join(empty)}")
        write_plan(plan, args.out)
        return
    default_globs = corpus.get("defaults", {}).get("globs", [])
    wanted = {s.strip().lower() for s in args.sources.split(",") if s.strip()}
    include_step = args.step.lower() == "true"

    listed = {s["repo"].lower() for s in corpus["source"]}
    unknown = sorted(wanted - listed)
    if unknown:
        sys.exit(f"not in {args.corpus}: {', '.join(unknown)}")

    sources, files = [], []
    for src in corpus["source"]:
        repo = src["repo"]
        if wanted and repo.lower() not in wanted:
            continue
        entry = {"repo": repo, "license": src["license"], "status": "planned", "reason": None,
                 "sha": None, "files": 0, "bytes": 0}
        sources.append(entry)
        try:
            actual = gh_api(f"repos/{repo}/license", ".license.spdx_id")
            if actual != src["license"]:
                entry.update(status="skipped", reason=f"licence is {actual or 'none'}, listed as {src['license']}")
                continue
            branch = gh_api(f"repos/{repo}", ".default_branch")
            sha = gh_api(f"repos/{repo}/commits/{branch}", ".sha")
            entry["sha"] = sha
            globs = src.get("globs", default_globs)
            if not include_step:
                globs = [g for g in globs if g.lower() not in STEP_GLOBS]
            exclude = src.get("exclude", [])
            presets = src.get("file_presets", {})
            for path, size in list_tree(repo, sha):
                if not matches(path, globs) or matches(path, exclude):
                    continue
                preset = next((p for g, p in presets.items() if matches(path, [g])), args.preset)
                files.append({"source": repo, "path": path, "size": size or 0,
                              "size_known": size is not None, "preset": preset, "sha": sha})
                entry["files"] += 1
                entry["bytes"] += size or 0
        except (RuntimeError, subprocess.CalledProcessError) as err:
            entry.update(status="skipped", reason=f"could not list: {str(err)[:200]}")

    for i, f in enumerate(files, 1):
        f["id"] = file_id(i, f["path"])
    chunks = []
    for n, chunk in enumerate(chunk_files(files), 1):
        repos = sorted({f["source"] for f in chunk})
        label = repos[0].split("/")[1] if len(repos) == 1 else f"{len(repos)} repositories"
        chunks.append({"chunk": f"{n:03d}", "label": f"{label} ({len(chunk)} files)", "files": chunk})

    plan = {"sources": sources, "chunks": chunks, "files": len(files)}
    write_plan(plan, args.out)


if __name__ == "__main__":
    main()
