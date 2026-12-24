#!/usr/bin/env python3
"""Put the output of calm docify in docs/: postprocess.py <build> <docs>

- remove the old pages first, so that nothing stays of a node that is gone
- leave out the website that docify makes around the pages
- point the pages to the model at its place in docs/
- give every diagram a fixed id in place of a random one, so that the same model gives the same files
- write docs/calm/generated.sha256, with which check_calm.py sees that the pages belong to the model
"""
import os
import pathlib
import re
import shutil
import sys

from check_calm import checksum

GENERATED = ("index.md", "_diagrams", "nodes", "relationships", "flows", "uml")


def page(path, docs, model):
    text = path.read_text(encoding="utf-8")
    for key, target in (("architecture", model), ("url-to-local-file-mapping", docs / "calm/url-mapping.json")):
        text = re.sub(rf"^{key}: .*$", f"{key}: {os.path.relpath(target, path.parent)}", text, count=1, flags=re.M)
    text = re.sub(r"[ \t]+$", "", text, flags=re.M).rstrip("\n") + "\n"
    path.write_text(re.sub(r"\n{3,}", "\n\n", text), encoding="utf-8")


def diagram(path):
    text = path.read_text(encoding="utf-8")
    found = re.search(r'<svg[^>]*\bid="(diagram-[a-z0-9]+)"', text)
    if found:
        name = "diagram-" + re.sub(r"[^A-Za-z0-9-]", "-", path.stem)
        path.write_text(re.sub(re.escape(found.group(1)) + r"(?![a-z0-9])", name, text), encoding="utf-8")


def main(build, docs):
    model = next(docs.glob("calm/*.architecture.json"))
    pages = diagrams = 0
    for name in GENERATED:
        target, source = docs / name, build / "uml" if name == "uml" else build / "site/docs" / name
        if target.is_dir():
            shutil.rmtree(target)
        elif target.exists():
            target.unlink()
        if source.is_dir():
            shutil.copytree(source, target)
        elif source.exists():
            shutil.copy(source, target)
        for path in [target] if target.is_file() else sorted(target.rglob("*")):
            if path.suffix == ".md":
                page(path, docs, model)
                pages += 1
            elif path.suffix == ".svg":
                diagram(path)
                diagrams += 1
    (docs / "calm/generated.sha256").write_text(checksum(docs) + "\n", encoding="utf-8")
    print(f"OK    {pages} pages and {diagrams} diagrams")


if __name__ == "__main__":
    main(pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]))
