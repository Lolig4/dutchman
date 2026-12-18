#!/usr/bin/env python3
"""Fail when checked text uses British spellings.

Dutchman's text is American English: color, behavior, recognize, organize, normalize, initialize,
center, license, gray, canceled, favor, modeling, millimeter, meter. This scans the user-facing
text: the Markdown files at the top (README, CONTRIBUTING, AGENTS, CHANGELOG) and NOTICE, docs/, the
READMEs in assets/ and corpus/, release-notes/, changelog.d/, skills/, and the string literals in
crates/**/*.rs, including comments and test function names. A justified exception (an identifier or
JSON key that is part of a stable interface, a quote of another program's own text, a proper name) goes in
scripts/american-english-allowlist.txt: one line per file and word, with the reason.

    python3 scripts/check-american-english.py            # check
    python3 scripts/check-american-english.py --list     # print every hit, allowed or not
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
ALLOWLIST = ROOT / "scripts" / "american-english-allowlist.txt"
# Stems match inside a word (recognise, recognised, recognising, normalisation ...); the rest are whole words.
STEMS = ("colour", "behaviour", "recognis", "organis", "normalis", "initialis", "centre", "licence",
         "favour", "modelling", "millimetre", "centimetre", "honour", "artefact", "catalogue",
         "summaris", "optimis(?!t)", "serialis", "neighbour", "labelled", "modelled", "travell")
WORDS = ("grey", "cancelled", "cancelling", "metre", "metres", "programme", "judgement", "fulfil",
         "analyse", "analysed")
PATTERN = re.compile(
    r"(?:" + "|".join(STEMS) + r")|\b(?:" + "|".join(WORDS) + r")\b", re.IGNORECASE
)
TEXT_DIRS = ("docs", "release-notes", "changelog.d", "skills")
TEXT_SUFFIXES = {".md", ".txt", ".toml", ".json", ".yml", ".yaml", ".html", ".sh", ".py", ".rs"}


def rust_tokens(source: str):
    """Yield (kind, line, start, end) for Rust strings, comments, and characters."""
    i, n, line = 0, len(source), 1
    while i < n:
        c = source[i]
        if c == "\n":
            line += 1
            i += 1
        elif source.startswith("//", i):
            start, number = i, line
            while i < n and source[i] != "\n":
                i += 1
            yield "comment", number, start, i
        elif source.startswith("/*", i):
            start, number = i, line
            depth = 0
            while i < n:
                if source.startswith("/*", i):
                    depth += 1
                    i += 2
                elif source.startswith("*/", i):
                    depth -= 1
                    i += 2
                    if depth == 0:
                        break
                else:
                    line += source[i] == "\n"
                    i += 1
            yield "comment", number, start, i
        elif c == "r" and re.match(r'r#*"', source[i:]) and (i == 0 or not (source[i - 1].isalnum() or source[i - 1] == "_")):
            hashes = len(re.match(r"r(#*)", source[i:]).group(1))
            start = i + 2 + hashes
            end = source.find('"' + "#" * hashes, start)
            end = n if end < 0 else end
            yield "string", line, start, end
            line += source.count("\n", i, end)
            i = end + 1 + hashes
        elif c == '"':
            start = i + 1
            i += 1
            while i < n and source[i] != '"':
                i += 2 if source[i] == "\\" else 1
            yield "string", line, start, i
            line += source.count("\n", start, min(i, n))
            i += 1
        elif c == "'":
            m = re.match(r"'(?:\\.[^']*|[^\\'])'", source[i:i + 12])
            if m:
                yield "char", line, i, i + len(m.group(0))
            i += len(m.group(0)) if m else 1
        else:
            i += 1


def string_literals(source: str):
    """Yield string spans for callers that only need literals."""
    for kind, line, start, end in rust_tokens(source):
        if kind == "string":
            yield line, start, end


def rust_text(source: str):
    """Yield strings, comments, and names of functions bearing a test attribute."""
    code = list(source)
    for kind, line, start, end in rust_tokens(source):
        if kind != "char":
            yield line, start, end, False
        # Hide token contents, preserving offsets and newlines for attribute matching.
        for i in range(start, end):
            if code[i] != "\n":
                code[i] = " "
    masked = "".join(code)
    pattern = re.compile(
        r"#\[\s*(?:[A-Za-z_][\w]*::)*test\s*(?:\([^]]*\))?\]"
        r"(?:\s*#\[[^]]*\])*\s*(?:pub(?:\([^)]*\))?\s+)?"
        r"(?:async\s+)?fn\s+(?:r#)?([A-Za-z_]\w*)"
    )
    for match in pattern.finditer(masked):
        start, end = match.span(1)
        yield 1 + source.count("\n", 0, start), start, end, True

def rust_literals(source: str):
    """Yield production text, excluding test items and machine-readable tokens.

    Mask lexical trivia before balancing items so braces in messages and comments
    cannot end a test module. Keep offsets intact for diagnostics.
    """
    literals = list(string_literals(source))
    masked = list(source)
    for _, a, b in literals:
        masked[a:b] = " " * (b - a)
    # Strings have already been hidden, so comment markers in them are harmless.
    code = "".join(masked)
    i = 0
    while i < len(code):
        start = i
        if code.startswith("//", i):
            end = code.find("\n", i)
            i = len(code) if end < 0 else end
        elif code.startswith("/*", i):
            depth, i = 1, i + 2
            while i < len(code) and depth:
                if code.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif code.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
        else:
            char = re.match(r"'(?:\\.|[^'\\])'", code[i:i + 12])
            if char:
                i += len(char.group())
            else:
                i += 1
                continue
        masked[start:i] = " " * (i - start)
    code = "".join(masked)
    tests = []
    for match in re.finditer(r"#\s*\[\s*(?:cfg\s*\(\s*test\s*\)|test)\s*\]", code):
        # Attributes belong to the following item (module, function, or import).
        opening = re.search(r"[;{]", code[match.end():])
        if opening is None:
            continue
        end = match.end() + opening.end()
        if opening.group() == "{":
            balance = 1
            while end < len(code) and balance:
                balance += (code[end] == "{") - (code[end] == "}")
                end += 1
        tests.append((match.start(), end))
    for number, a, b in literals:
        if any(start <= a < end for start, end in tests):
            continue
        text = source[a:b]
        # Bare tokens are usually JSON keys, format keywords, paths, or IDs.
        # Short visible labels still need checking at their message/UI sinks.
        if re.fullmatch(r"[\w./:#-]+", text):
            prefix = code[max(0, a - 160):a - 1]
            if not re.search(
                r"(?:message|reason|label|title|description|help|heading|button|"
                r"checkbox|radio_value|selectable_label|tooltip|context|bail|anyhow|"
                r"println|eprintln|warn|error|info)(?:!|\s)*[(:]\s*(?:r\#*)?$",
                prefix,
            ):
                continue
        yield number, a, b

def text_files():
    for name in sorted(p.name for p in ROOT.iterdir() if p.suffix == ".md" or p.name == "NOTICE"):
        yield ROOT / name
    for folder in TEXT_DIRS:
        for path in sorted((ROOT / folder).rglob("*")):
            if path.is_file() and path.suffix in TEXT_SUFFIXES - {".rs"}:
                yield path
    for path in sorted((ROOT / "assets").rglob("*.md")) + sorted((ROOT / "corpus").rglob("*.md")):
        yield path


def spans(text: str):
    """The (start, end, word) of every British spelling in `text`, leaving out an ALL-CAPS token
    (a STEP keyword such as COLOUR_RGB, or a constant)."""
    for m in PATTERN.finditer(text):
        a, b = m.start(), m.end()
        while a > 0 and (text[a - 1].isalnum() or text[a - 1] == "_"):
            a -= 1
        while b < len(text) and (text[b].isalnum() or text[b] == "_"):
            b += 1
        if text[a:b].isupper():
            continue
        yield m.start(), m.end(), m.group(0).lower()


def hits():
    """(relative path, line, word, text, start, end) for every British spelling in checked text."""
    found = []
    for path in text_files():
        rel = path.relative_to(ROOT).as_posix()
        for number, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
            found += [(rel, number, w, line, s, e) for s, e, w in spans(line)]
    for path in sorted((ROOT / "crates").glob("*/**/*.rs")):
        rel = path.relative_to(ROOT).as_posix()
        source = path.read_text(encoding="utf-8")
        found_here = []
        # Comments and test function names are checked in every Rust file.
        for number, a, b, identifier in rust_text(source):
            if identifier or source.startswith(("//", "/*"), a):
                found_here.append((number, a, b, identifier))
        # Production string literals follow the message rules; test items are skipped.
        if "src" in path.relative_to(ROOT).parts and not (
            path.stem in {"test", "tests"} or "tests" in path.parts
        ):
            found_here += [(n, a, b, False) for n, a, b in rust_literals(source)]
        for number, a, b, identifier in found_here:
            text = source[a:b]
            checked = text.replace("_", " ") if identifier else text
            found += [(rel, number + text.count("\n", 0, s), w, text, s, e) for s, e, w in spans(checked)]
    return found


def allowed():
    """{path: [fragment]} from the allowlist: path, fragment, reason separated by tabs. A hit inside an
    occurrence of the fragment is allowed; a fragment starting with `=` must be the whole line or string."""
    result = {}
    for line in ALLOWLIST.read_text(encoding="utf-8").splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        name, fragment, reason = line.split("\t", 2)
        if not reason.strip():
            raise SystemExit(f"{ALLOWLIST.name}: no reason for {name} {fragment}")
        result.setdefault(name, []).append(fragment)
    return result


def is_allowed(rel, text, start, end, allow, used=None):
    for fragment in allow.get(rel, ()):
        if fragment.startswith("="):
            if text.strip() == fragment[1:]:
                if used is not None:
                    used.add((rel, fragment))
                return True
            continue
        at = text.find(fragment)
        while at >= 0:
            if at <= start and end <= at + len(fragment):
                if used is not None:
                    used.add((rel, fragment))
                return True
            at = text.find(fragment, at + 1)
    return False


def violations(found, allow, used=None):
    return [h for h in found if not is_allowed(h[0], h[3], h[4], h[5], allow, used)]


def first_line(text):
    return text.strip().splitlines()[0][:100] if text.strip() else ""


def main() -> int:
    found = hits()
    allow = allowed()
    if "--list" in sys.argv:
        for rel, number, word, text, *_ in found:
            print(f"{rel}:{number}: {word}: {first_line(text)}")
        return 0
    used = set()
    bad = violations(found, allow, used)
    for rel, number, word, text, *_ in bad:
        print(f"{rel}:{number}: British spelling '{word}': {first_line(text)}")
    for name, fragments in sorted(allow.items()):
        for fragment in fragments:
            if (name, fragment) not in used:
                print(f"note: {name} no longer needs the allowlist entry '{fragment}'")
    if bad:
        print(
            "\nDutchman's text is American English (color, behavior, recognize, center, license, gray,"
            "\ncanceled, modeling, millimeter). A justified exception (a stable identifier or JSON key, a quote"
            "\nof another program's own text, a proper name) goes in scripts/american-english-allowlist.txt."
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
