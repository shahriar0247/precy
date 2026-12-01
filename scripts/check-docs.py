#!/usr/bin/env python3
"""Check repository documentation links and committed gallery assets, offline."""
from pathlib import Path
import re
import struct
import sys
from urllib.parse import unquote, urlsplit
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
errors = []
files = sorted([*ROOT.glob('*.md'), *ROOT.glob('docs/**/*.md'), *ROOT.glob('.github/**/*.md')])

def headings(path):
    text = path.read_text(encoding='utf-8')
    anchors, counts = set(), {}
    for title in re.findall(r'^#{1,6}\s+(.+?)\s*#*$', text, re.M):
        title = re.sub(r'[`*_]', '', title).lower()
        slug = re.sub(r'[^\w\- ]', '', title).replace(' ', '-')
        count = counts.get(slug, 0)
        anchors.add(f'{slug}-{count}' if count else slug)
        counts[slug] = count + 1
    return anchors

for path in files:
    text = path.read_text(encoding='utf-8')
    targets = re.findall(r'!?\[[^\]]*\]\(([^)\n]+)\)', text)
    targets += re.findall(r'(?:src|href)=[\"\']([^\"\']+)[\"\']', text)
    for target in targets:
        target = target.split(' "', 1)[0].strip('<>')
        url = urlsplit(target)
        if url.scheme or url.netloc or target.startswith('//'):
            continue
        resolved = (path.parent / unquote(url.path)).resolve() if url.path else path
        if not resolved.is_relative_to(ROOT) or not resolved.exists():
            errors.append(f'{path.relative_to(ROOT)}: missing local target {target}')
        elif url.fragment and resolved.suffix == '.md' and unquote(url.fragment) not in headings(resolved):
            errors.append(f'{path.relative_to(ROOT)}: missing heading {target}')

for name in ['computers', 'displays', 'video-feed', 'files', 'settings']:
    path = ROOT / 'assets' / 'screenshots' / f'{name}.png'
    if not path.exists():
        errors.append(f'missing screenshot: {path.relative_to(ROOT)}')
        continue
    data = path.read_bytes()
    if data[:8] != b'\x89PNG\r\n\x1a\n' or len(data) < 24:
        errors.append(f'invalid PNG: {name}')
    else:
        width, height = struct.unpack('>II', data[16:24])
        if width < 800 or height < 500 or len(data) > 4 * 1024 * 1024:
            errors.append(f'unexpected screenshot size: {name} ({width}x{height}, {len(data)} bytes)')
for svg in ['assets/precy.svg', 'assets/readme-banner.svg']:
    try:
        ET.parse(ROOT / svg)
    except (ET.ParseError, OSError) as error:
        errors.append(f'{svg}: {error}')

if errors:
    print('\n'.join(errors), file=sys.stderr)
    sys.exit(1)
print(f'Checked {len(files)} Markdown files, local links/anchors, 5 PNG screenshots, and 2 SVG assets.')
