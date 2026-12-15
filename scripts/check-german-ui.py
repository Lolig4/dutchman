"""Check German desktop catalogs and static text passed to UI widgets."""
import json
import re
from pathlib import Path
# Tokenize comments and strings before looking for calls; punctuation in either cannot alter nesting.
TOKEN=re.compile(r"""//[^\n]*|/\*[\s\S]*?\*/|r"[^"]*"|r(#+)"[\s\S]*?"\1|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])'|[A-Za-z_][A-Za-z_0-9]*|\S""", re.DOTALL)
METHODS=set('label button heading small_button selected_text small weak strong monospace colored_label checkbox radio_value selectable_value selectable_label on_hover_text on_disabled_hover_text hint_text set_title link hyperlink hyperlink_to menu_button collapsing toggle_value'.split())
CONSTRUCTORS=set('Window Button Label RichText Link Checkbox RadioButton CollapsingHeader'.split())
def rust_string(token):
    if token.startswith('r'):
        first, last = token.index('"'), token.rindex('"')
        return token[first + 1:last]
    return json.loads(re.sub(r"\\\n\s*", "", token), strict=False)


def literals(s):
    ts=[m for m in TOKEN.finditer(s) if not m.group().startswith(('//','/*'))]
    found={}
    for i,t in enumerate(ts):
        name=t.group()
        widget=(i and ts[i-1].group()=='.' and name in METHODS) or name in {'section_label', 'header_button', 'text_with_links'} or (name=='new' and i>=3 and ts[i-3].group() in CONSTRUCTORS)
        if not widget or i+1>=len(ts) or ts[i+1].group()!='(':continue
        depth=0
        for j in range(i+1,len(ts)):
            v=ts[j].group()
            if v=='(':depth+=1
            if v==')':
                depth-=1
                if not depth:break
            if (v.startswith('"') or re.match(r'r#*"', v)) and re.search('[A-Za-z]',v):
                # Catalog placeholders and source literals inside translation calls already have coverage.
                stack=[]
                for k in range(i+1,j):
                    token=ts[k].group()
                    if token=='(':
                        head=k-1
                        macro = head>=0 and ts[head].group()=='!'
                        if macro:head-=1
                        stack.append((ts[head].group() + ('!' if macro else '')) if head>=0 else '')
                    elif token==')' and stack:stack.pop()
                if any(call in {'text','format','board_text','current_text','t','cfg','cfg!','metadata','join'} for call in stack):continue
                if 'format!' in stack and not re.search('[A-Za-z]', re.sub(r'\{[^}]*\}', '', rust_string(v))):continue
                found[ts[j].start()]=(ts[j].end(),rust_string(v))
    return found


def production_source(source):
    # Remove test-only items, preserving offsets and line numbers for diagnostics.
    ranges = []
    for match in re.finditer(r'#\[cfg\(test\)\]', source):
        depth = 0
        opened = False
        for token in TOKEN.finditer(source, match.end()):
            value = token.group()
            if value == '{':
                depth += 1
                opened = True
            elif value == '}':
                depth -= 1
                if opened and depth == 0:
                    ranges.append((match.start(), token.end()))
                    break
            elif value == ';' and not opened:
                ranges.append((match.start(), token.end()))
                break
    for start, end in reversed(ranges):
        source = source[:start] + re.sub(r'[^\n]', ' ', source[start:end]) + source[end:]
    return source

ROOT = Path(__file__).resolve().parents[1]

def unreferenced_widget_keys(definitions, production):
    """Do not let a reverse English lookup hide dead Text variants from the audit."""
    keys = re.findall(
        r'([A-Za-z_][A-Za-z_0-9]*)\s*=>\s*"(ui\.(?:audit|helper|formatted)_\d+)"',
        definitions,
    )
    used = set(re.findall(r'\bText::([A-Za-z_][A-Za-z_0-9]*)', production))
    return [f'{key}: Text::{variant} has no production call site'
            for variant, key in keys if variant not in used]


def audit(root=ROOT):
    catalogs = root / 'crates/dutchman-gui/locales'
    en = json.loads((catalogs / 'en.json').read_text())
    de = json.loads((catalogs / 'de.json').read_text())
    failures = []
    production = []
    for key, source in en.items():
        if key not in de or de[key]['source'] != source or not de[key]['text'].strip():
            failures.append(f'{key}: missing current German translation')
    for path in (root / 'crates/dutchman-gui/src').rglob('*.rs'):
        if 'tests' in path.parts or path.name == 'i18n.rs':
            continue
        source = production_source(path.read_text())
        for start, (_, value) in literals(source).items():
            if value in {'electronics', 'app', '<company>.onshape.com', '{RELEASES}/tag/{}'}:  # Source ids, a host hint, and release URLs are language-neutral.
                continue
            failures.append(f'{path.relative_to(root)}:{source[:start].count(chr(10))+1}: {value}')
        if re.search(r'\bui_text\s*\(', source):
            failures.append(f'{path.relative_to(root)}: use an explicit Text key')
        production.append(source)
    definitions = (root / 'crates/dutchman-gui/src/i18n.rs').read_text()
    failures.extend(unreferenced_widget_keys(definitions, '\n'.join(production)))
    return failures

if __name__ == '__main__':
    failures = audit()
    print('\n'.join(failures) if failures else 'German UI catalog and widget audit passed')
    raise SystemExit(bool(failures))
