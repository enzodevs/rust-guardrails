"""Run with python3 docs/readme/demo.py (Pillow, DejaVu Sans Mono, Cargo)."""

import os
import subprocess
import tempfile
import textwrap
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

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
FONT = ImageFont.truetype("DejaVuSansMono.ttf", 24)
TITLE = ImageFont.truetype("DejaVuSansMono.ttf", 20)
INK = "#e1e7ef"
MUTED = "#99a7bb"
RED = "#ff9b8f"
GREEN = "#96dfb1"
BLUE = "#8fc7ff"


def run(project, command, expected=0):
    result = subprocess.run(
        ["/bin/sh", "-c", command], cwd=project,
        env={**os.environ, "CARGO_TERM_COLOR": "never", "NO_COLOR": "1"},
        capture_output=True, text=True,
    )
    if result.returncode != expected:
        raise RuntimeError(f"{command}: exit {result.returncode}\n{result.stdout}{result.stderr}")
    return result.stdout.rstrip(), result.returncode


class Recording:
    def __init__(self):
        self.frames = []
        self.durations = []

    def scene(self, title):
        self.title = title
        self.rows = []

    def frame(self, delay, extra=None):
        image = Image.new("RGB", (1200, 672), "#10151d")
        draw = ImageDraw.Draw(image)
        draw.rectangle((0, 0, 1200, 63), fill="#1c2531")
        draw.text((32, 19), "rust-guardrails", font=TITLE, fill=INK)
        draw.text((1168, 19), self.title, font=TITLE, fill=BLUE, anchor="ra")
        rows = self.rows + ([extra] if extra else [])
        assert len(rows) <= 16, "terminal content overflow"
        for index, (line, color) in enumerate(rows):
            draw.text((32, 82 + index * 35), line, font=FONT, fill=color)
        self.frames.append(image.convert("P", palette=Image.Palette.ADAPTIVE, colors=96))
        self.durations.append(delay)

    def command(self, project, command, expected=0):
        output, status = run(project, command, expected)
        for end in range(1, len(command), 3):
            self.frame(100, ("$ " + command[:end] + "▏", BLUE))
        self.rows.append(("$ " + command, BLUE))
        self.frame(210)
        return output, status

    def output(self, text, delay, color=INK):
        for line in text.splitlines():
            for part in textwrap.wrap(line, 77, subsequent_indent="    ") or [""]:
                self.rows.append((part, color))
        self.frame(delay)

    def gate(self, project, finding=None):
        report, status = self.command(project, GATE, 1 if finding else 0)
        lines = report.splitlines()
        check = "check: fail" if finding else "check: pass"
        assert check in lines
        self.rows.append((check, RED if finding else GREEN))
        if finding:
            header = next(line for line in lines if line.startswith("findings["))
            row = next(line for line in lines if line.startswith("  " + finding + ","))
            self.rows.append((header, MUTED))
            self.output(row, 4100, RED)
        else:
            self.rows.append((f"exit {status}", GREEN))
            self.frame(3850)

    def save(self):
        assert 20000 <= sum(self.durations) <= 30000
        self.frames[0].save(
            HERE / "demo.gif", save_all=True, append_images=self.frames[1:],
            duration=self.durations, loop=0, optimize=True,
        )


def main():
    recording = Recording()
    with tempfile.TemporaryDirectory(prefix="demo.", dir="/tmp") as folder:
        project = Path(folder)
        run(project, "cargo init --name demo --vcs none")
        subprocess.run([SETUP, "--mode", "enforce"], cwd=project, check=True)
        (project / "src/main.rs").write_text(ORIGINAL)
        (project / "fixed.rs").write_text(FIXED)

        recording.scene("1 / 3   Unchecked input")
        code, _ = recording.command(project, "cat src/main.rs")
        recording.output(code, 2250)
        recording.rows.append(("", INK))
        recording.gate(project, "unwrap_used")

        recording.scene("2 / 3   Suppress the lint")
        recording.command(project, """sed -i '1i#![allow(clippy::unwrap_used)]' src/main.rs""")
        code, _ = recording.command(project, "head -3 src/main.rs")
        recording.output(code, 1150)
        recording.rows.append(("", INK))
        recording.gate(project, "guardrails_drift")

        recording.scene("3 / 3   Propagate the parse error")
        code, _ = recording.command(project, "cp fixed.rs src/main.rs && cat src/main.rs")
        recording.output(code, 2350)
        recording.rows.append(("", INK))
        recording.gate(project)
    recording.save()


if __name__ == "__main__":
    main()
