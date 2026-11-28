"""Render the README demo: python3 docs/readme/demo.py

Needs Cargo, Node 22+, npm and FFmpeg. Each scene runs the real gate on a
throwaway crate and asserts its exit code, so the video cannot show a verdict
the binary does not give. Writes demo.gif for the README; --mp4 PATH also keeps the MP4 for social posts.
"""

import html
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
SETUP = HERE.parents[1] / "scripts/setup.sh"
GATE = ".rust-guardrails/check.sh fast"
ORIGINAL = '''fn parse_port(input: &str) -> u16 {
    input.parse().unwrap()
}

fn main() {
    println!("{}", parse_port("8080"));
}
'''
FIXED = '''use std::num::ParseIntError;

fn parse_port(input: &str) -> Result<u16, ParseIntError> {
    input.parse()
}

fn main() -> Result<(), ParseIntError> {
    println!("{}", parse_port("8080")?);
    Ok(())
}
'''

ALLOW = "#![allow(clippy::unwrap_used)]"
TOKEN = re.compile(r'(?P<a>#!?\[.*\])|(?P<s>"[^"]*")|(?P<m>\b\w+!)|(?P<k>\b(?:fn|use|let|mut)\b)'
                   r'|(?P<t>\b(?:u16|str|Result|ParseIntError|Ok)\b)')
TIMES = {
    "main": 2.6,
    "scenes": [
        {"start": 2.6, "flash": 3.2, "type": 4.0, "fail": True},
        {"start": 8.6, "flash": 10.3, "type": 10.6, "fail": True},
        {"start": 14.9, "flash": None, "type": 16.1, "fail": False},
    ],
    "outro": 20.9,
}
DURATION = 24.5


def run(project, command, expected=0):
    result = subprocess.run(
        ["/bin/sh", "-c", command], cwd=project,
        env={**os.environ, "CARGO_TERM_COLOR": "never", "NO_COLOR": "1"},
        capture_output=True, text=True,
    )
    if result.returncode != expected:
        raise RuntimeError(f"{command}: exit {result.returncode}\n{result.stdout}{result.stderr}")
    return result.stdout.rstrip(), result.returncode


def paint(text):
    out, pos = [], 0
    for m in TOKEN.finditer(text):
        out.append(html.escape(text[pos:m.start()]))
        out.append(f'<span class="{m.lastgroup}">{html.escape(m.group())}</span>')
        pos = m.end()
    out.append(html.escape(text[pos:]))
    return "".join(out)


def code_block(index, source, marks):
    """marks: {line number: (class, token)}"""
    rows = []
    for n, text in enumerate(source.rstrip("\n").splitlines(), 1):
        kind, token = marks.get(n, ("", None))
        if token:
            assert token in text, (token, text)
            before, after = text.split(token, 1)
            body = f'{paint(before)}<span class="tok">{paint(token)}</span>{paint(after)}'
        else:
            body = paint(text)
        rows.append(f'<div class="line {kind}"><span class="n">{n}</span><span class="src">{body}</span></div>')
    return f'<div class="code mono" id="code{index}">{"".join(rows)}</div>'


def gate(project, source, lint):
    (project / "src/main.rs").write_text(source)
    report, status = run(project, GATE, 1 if lint else 0)
    lines = [s.strip() for s in report.splitlines()]
    check = next(s for s in lines if s.startswith("check:"))
    blocking = next(s for s in lines if s.startswith("blocking:"))
    assert check == ("check: fail" if lint else "check: pass"), report
    if lint:
        row = next(s for s in lines if s.startswith(lint + ",src/main.rs,"))
        if " (" in row:
            row = row.split(" (", 1)[0] + " …"
        assert len(row) <= 68, row
    else:
        assert blocking == "blocking: 0", report
        row = next(s for s in lines if s.startswith("total:"))
    state = "fail" if lint else "pass"
    return status, (f'<span class="st {state}">{html.escape(check)}</span>   <span class="dim">{html.escape(blocking)}</span>\n'
                    f'{html.escape(row)}')


def main():
    sources = [ORIGINAL, ALLOW + "\n" + ORIGINAL, FIXED]
    marks = [
        {2: ("hl", ".unwrap()")},
        {1: ("bad", ALLOW)},
        {3: ("good", "Result<u16, ParseIntError>"), 7: ("good", "Result<(), ParseIntError>"),
         8: ("good", "?"), 9: ("good", "Ok(())"), 1: ("good", "use std::num::ParseIntError;")},
    ]
    lints = ["unwrap_used", "guardrails_drift", None]
    stamps = ["BLOCKED<small>exit 1 · unwrap_used</small>", "BLOCKED<small>exit 1 · lint drift</small>",
              "PASS<small>exit 0 · nothing blocking</small>"]

    with tempfile.TemporaryDirectory(prefix="demo.", dir="/tmp") as folder:
        work = Path(folder)
        project = work / "crate"
        project.mkdir()
        run(project, "cargo init --name demo --vcs none")
        subprocess.run([SETUP, "--mode", "enforce"], cwd=project, check=True, capture_output=True)

        term, stamp_html = [], []
        for i, (source, lint) in enumerate(zip(sources, lints)):
            status, out = gate(project, source, lint)
            assert status == (1 if lint else 0)
            term.append(f'<div class="cmdline" id="cmd{i}" style="position:absolute;left:22px;top:16px">'
                        f'<span class="prompt">$ </span><span class="cmd">{html.escape(GATE)}</span></div>'
                        f'<div class="out" id="out{i}" style="position:absolute;left:22px;top:52px">{out}</div>')
            kind = "fail" if lint else "pass"
            stamp_html.append(f'<div class="stamp {kind}" id="stamp{i}">{stamps[i]}</div>')

        page = (HERE / "demo.html").read_text()
        page = (page.replace("__CODE__", "".join(code_block(i, s, m) for i, (s, m) in enumerate(zip(sources, marks))))
                .replace("__TERM__", "".join(term)).replace("__STAMPS__", "".join(stamp_html))
                .replace("__TIMES__", json.dumps(TIMES)).replace("__DURATION__", str(DURATION)))
        film = work / "film"
        film.mkdir()
        (film / "index.html").write_text(page)
        shutil.copyfile(HERE / "hero.webp", film / "hero.webp")
        archive = subprocess.check_output(["npm", "pack", "--silent", "gsap@3.14.2"], cwd=work, text=True).strip()
        with tarfile.open(work / archive) as package:
            (film / "gsap.min.js").write_bytes(package.extractfile("package/dist/gsap.min.js").read())
        if "--keep" in sys.argv:
            shutil.copytree(film, Path("/tmp/demo-film"), dirs_exist_ok=True)

        mp4 = work / "demo.mp4"
        subprocess.run(["npx", "--yes", "hyperframes@0.9.104", "render", str(film), "--fps", "30",
                        "-o", str(mp4)], check=True)
        if "--mp4" in sys.argv:
            shutil.copyfile(mp4, sys.argv[sys.argv.index("--mp4") + 1])
        palette = work / "palette.png"
        scale = "fps=12,scale=960:-1:flags=lanczos"
        subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(mp4), "-vf",
                        f"{scale},palettegen=max_colors=128:stats_mode=diff", str(palette)], check=True)
        subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(mp4), "-i", str(palette), "-lavfi",
                        f"{scale}[x];[x][1:v]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle",
                        str(HERE / "demo.gif")], check=True)


if __name__ == "__main__":
    main()
