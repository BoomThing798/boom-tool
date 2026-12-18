"""Prepare an ephemeral checkout for a Windows release."""
import os
import re
import subprocess
from pathlib import Path


def git(*args):
    return subprocess.check_output(["git", *args], encoding="utf-8").strip()


def version(value):
    return tuple(map(int, value.removeprefix("v").split(".")))


def prepare():
    head = git("rev-parse", "HEAD")
    tags = [t for t in git("tag", "--merged", "HEAD").splitlines()
            if re.fullmatch(r"v\d+\.\d+\.\d+", t)]
    previous = max(tags, key=version, default=None)
    if previous and git("rev-list", "-1", previous) == head:
        return
    manifest = Path("Cargo.toml")
    source = manifest.read_text(encoding="utf-8")
    base = re.search(r'^version = "(\d+\.\d+\.\d+)"', source, re.M)[1]
    major, minor, patch = version(previous or "0.0.0")
    current = ".".join(map(str, max(version(base), (major, minor, patch + 1))))
    for file, prefix in [(manifest, ""), (Path("Cargo.lock"), 'name = "boom-tool"\n')]:
        text = file.read_text(encoding="utf-8")
        before = prefix + f'version = "{base}"'
        assert before in text
        file.write_text(text.replace(before, prefix + f'version = "{current}"', 1),
                        encoding="utf-8", newline="\n")
    changes = git("log", "--no-merges", "--format=- %s%n%b",
                  previous + "..HEAD" if previous else "-1")
    notes = "## 更新内容\n\n" + changes + "\n\nWindows x64 用户请下载 **Boom-Desktop-Setup-x64.exe**。免安装版为 **Boom-Desktop-x64.exe**。\n"
    Path("release-notes.md").write_text(notes, encoding="utf-8")
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
        print(f"tag=v{current}", file=out)


if __name__ == "__main__":
    prepare()
