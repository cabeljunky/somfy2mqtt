#!/usr/bin/env python3
"""Check the CALM model in docs/calm, with only the standard library: check_calm.py [--model] <docs>

- the required fields, the values that CALM 1.0 knows, and every reference between nodes, interfaces, relationships and flows
- the use cases (UC-n) and decisions (ADR-n) that the metadata names are in docs/use-cases.md and docs/decisions.md
- architecture.md shows every flow and control
- the generated pages belong to this model, unless --model is given: docs/calm/generated.sha256

validate.sh also checks the model with the CALM CLI.
"""
import hashlib
import json
import pathlib
import re
import sys

PROTOCOLS = {"HTTP", "HTTPS", "FTP", "SFTP", "JDBC", "WebSocket", "SocketIO", "LDAP", "AMQP", "TLS", "mTLS", "TCP"}
DIRECTIONS = {"source-to-destination", "destination-to-source"}
KINDS = {"interacts", "connects", "deployed-in", "composed-of", "options"}


def checksum(docs):
    """Of everything that the pages are made from"""
    digest = hashlib.sha256()
    for path in sorted([*docs.glob("calm/**/*.json"), *docs.glob("tooling/templates/**/*.md")]):
        digest.update(f"{path.relative_to(docs).as_posix()}\n".encode() + path.read_bytes())
    return digest.hexdigest()


def check(docs, pages):
    models = list(docs.glob("calm/*.architecture.json"))
    if len(models) != 1:
        return [f"{docs}/calm: expected one *.architecture.json, found {len(models)}"]
    model = json.loads(models[0].read_text(encoding="utf-8"))
    errors, nodes, relationships = [], {}, {}

    def need(item, keys, where):
        errors.extend(f"{where}: no {key}" for key in keys if key not in item)

    for node in model["nodes"]:
        where = f"node {node.get('unique-id')}"
        need(node, ["unique-id", "node-type", "name", "description"], where)
        if node["unique-id"] in nodes:
            errors.append(f"{where}: there are two")
        nodes[node["unique-id"]] = {i["unique-id"] for i in node.get("interfaces", [])}

    def reference(where, node, interfaces=()):
        if node not in nodes:
            errors.append(f"{where}: there is no node {node}")
        else:
            errors.extend(f"{where}: {node} has no interface {i}" for i in interfaces if i not in nodes[node])

    used = set()
    for relationship in model["relationships"]:
        where = f"relationship {relationship.get('unique-id')}"
        need(relationship, ["unique-id", "description", "relationship-type"], where)
        if relationship["unique-id"] in relationships:
            errors.append(f"{where}: there are two")
        relationships[relationship["unique-id"]] = relationship
        kinds = KINDS & set(relationship["relationship-type"])
        if len(kinds) != 1:
            errors.append(f"{where}: needs one of {sorted(KINDS)}")
            continue
        if relationship.get("protocol", "TCP") not in PROTOCOLS:
            errors.append(f"{where}: CALM 1.0 has no protocol {relationship['protocol']}")
        kind = kinds.pop()
        value = relationship["relationship-type"][kind]
        if kind == "connects":
            ends = [(value[end]["node"], value[end].get("interfaces", ())) for end in ("source", "destination")]
        else:
            ends = [(name, ()) for name in [value["actor" if kind == "interacts" else "container"], *value["nodes"]]]
        for node, interfaces in ends:
            reference(where, node, interfaces)
            used.add(node)
    errors.extend(f"node {node}: nothing uses it" for node in nodes if node not in used)

    for flow in model["flows"]:
        where = f"flow {flow.get('unique-id')}"
        need(flow, ["unique-id", "name", "description", "transitions"], where)
        steps = flow["transitions"]
        if [step["sequence-number"] for step in steps] != list(range(1, len(steps) + 1)):
            errors.append(f"{where}: the steps are not 1, 2, 3 ...")
        for step in steps:
            if step["relationship-unique-id"] not in relationships:
                errors.append(f"{where}: there is no relationship {step['relationship-unique-id']}")
            if step.get("direction", "source-to-destination") not in DIRECTIONS:
                errors.append(f"{where}: wrong direction {step['direction']}")

    mapping = json.loads((docs / "calm/url-mapping.json").read_text(encoding="utf-8"))
    errors.extend(f"url-mapping.json: there is no {file}" for file in mapping.values() if not (docs / "calm" / file).is_file())
    for name, control in model.get("controls", {}).items():
        for requirement in control["requirements"]:
            if requirement["requirement-url"] not in mapping:
                errors.append(f"control {name}: its requirement is not in url-mapping.json")

    for prefix, file in (("UC", "use-cases.md"), ("ADR", "decisions.md")):
        known = set(re.findall(rf"^## ({prefix}-\d+):", (docs / file).read_text(encoding="utf-8"), re.M))
        named = set(re.findall(rf"(?<![\w-]){prefix}-\d+", json.dumps([model["flows"], model["nodes"], model.get("controls")])))
        errors.extend(f"{file} has no {name}" for name in sorted(named - known))

    # architecture.md is kept by hand, so see that it shows every flow and control, and none that is gone
    overview = docs / "architecture.md"
    text = overview.read_text(encoding="utf-8") if overview.is_file() else ""
    shown = set(re.findall(r"\]\(flows/([a-z0-9-]+)\.md\)", text))
    errors.extend(f"architecture.md does not agree with the model about {name}" for name in sorted(shown ^ {f["unique-id"] for f in model["flows"]}))
    errors.extend(f"architecture.md has no control {name}" for name in model.get("controls", {}) if f"`{name}`" not in text)

    stamp = docs / "calm/generated.sha256"
    if pages and (not stamp.is_file() or stamp.read_text(encoding="utf-8").strip() != checksum(docs)):
        errors.append("the pages are older than the model: run docs/tooling/generate.sh")
    if not errors:
        print(f"OK    CALM model: {len(nodes)} nodes, {len(relationships)} relationships, {len(model['flows'])} flows")
    return errors


if __name__ == "__main__":
    arguments = sys.argv[1:]
    with_pages = "--model" not in arguments
    arguments = [a for a in arguments if a != "--model"]
    if len(arguments) != 1:
        sys.exit(__doc__)
    sys.exit("\n".join(check(pathlib.Path(arguments[0]), with_pages)) or None)
