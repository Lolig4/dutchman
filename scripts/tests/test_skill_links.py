"""Keep copied skills usable without the rest of the repository (no network)."""

import re
import unittest
from pathlib import Path
from urllib.parse import unquote, urlsplit


SKILLS = Path(__file__).resolve().parents[2] / "skills"
# Inline links/images, reference definitions, autolinks, and HTML links/images.
# Parenthesized destinations allow balanced parentheses, as GitHub URLs often do.
DESTINATION = r"<([^>\n]+)>|((?:[^\s()]+|\([^()]*\))+)"
LINKS = re.compile(
    r"\]\(\s*(?:" + DESTINATION + r")"
    r"|^ {0,3}\[[^\]\n]+\]:\s*(?:" + DESTINATION + r")"
    r"|<([A-Za-z][A-Za-z0-9+.-]*:[^>\s]+)>"
    r"|\b(?:href|src)=[\"']([^\"']+)[\"']",
    re.MULTILINE,
)


def destinations(text):
    for match in LINKS.finditer(text):
        yield next(group for group in match.groups() if group is not None)


def allowed(destination, document, folder):
    url = urlsplit(destination)
    if url.scheme or url.netloc:
        return url.scheme == "https" and bool(url.netloc)
    path = unquote(url.path)
    if path.startswith(("/", "\\")) or "\\" in path:
        return False
    target = (document.parent / path).resolve()
    return target.is_relative_to(folder.resolve()) and target.exists()


class SkillLinks(unittest.TestCase):
    def test_every_skill_markdown_link_is_standalone(self):
        documents = sorted(SKILLS.rglob("*.md"))
        self.assertTrue(documents, "No skill Markdown files found")
        for document in documents:
            # The top-level catalog stays inside skills; each installed skill
            # has its own boundary, including Markdown nested beneath it.
            relative = document.relative_to(SKILLS)
            folder = SKILLS / relative.parts[0] if len(relative.parts) > 1 else SKILLS
            for destination in destinations(document.read_text(encoding="utf-8")):
                with self.subTest(document=str(relative), destination=destination):
                    self.assertTrue(
                        allowed(destination, document, folder),
                        "Use an absolute HTTPS URL or an existing path inside this skill folder",
                    )

    def test_extract_link_forms(self):
        text = '''[inline](guide.md#usage) ![image](images/a.png)
[reference][ref]
[ref]: <reference.md> "Title"
<https://example.com/docs>
<a href="html.md">HTML</a>
[angle](<file name.md>)
[nested](https://example.com/a_(b))
'''
        self.assertEqual(list(destinations(text)), [
            "guide.md#usage", "images/a.png", "reference.md",
            "https://example.com/docs", "html.md", "file name.md",
            "https://example.com/a_(b)",
        ])

    def test_skill_boundary(self):
        document = SKILLS / "dutchman-converting" / "SKILL.md"
        folder = document.parent
        for destination in ("SKILL.md", "./SKILL.md#usage", "#usage", "https://example.com/docs"):
            with self.subTest(destination=destination):
                self.assertTrue(allowed(destination, document, folder))
        for destination in (
            "../../docs/mcp.md", "../README.md", "../other-skill/SKILL.md",
            "%2e%2e/README.md", "/docs/mcp.md", "//example.com/docs",
            "http://example.com", "mailto:help@example.com", "https:///missing-host",
            "file:///tmp/doc.md", "C:\\docs\\guide.md", "missing.md",
        ):
            with self.subTest(destination=destination):
                self.assertFalse(allowed(destination, document, folder))


if __name__ == "__main__":
    unittest.main()
