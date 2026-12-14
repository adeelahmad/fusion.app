"""Generates rust/plugins/compute/kit/src/aws/model.rs from the pinned AWS Smithy models (development only).

For each operation in ops.txt it keeps what a call needs and nothing else (no docs, no validation): the
service's protocol, version, signing name and JSON target; the operation's HTTP method, URI and status; and every
shape reachable from its input and output with each member's snake_case name (the node's param), its wire name
in that service's protocol, and where it goes (body, label, query, header, payload). Run with `python3 -I gen.py`
after `sh fetch.sh`; the output is committed, so building Fusion needs neither the models nor Python.
"""

import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
MODELS = os.environ.get("AWS_MODELS", os.path.expanduser("~/scratch/aws-models"))
OUT = os.path.join(HERE, "..", "..", "plugins", "compute", "kit", "src", "aws", "model.rs")

PROTOCOLS = {
    "aws.protocols#awsJson1_0": "Json10",
    "aws.protocols#awsJson1_1": "Json11",
    "aws.protocols#restJson1": "RestJson",
    "aws.protocols#restXml": "RestXml",
    "aws.protocols#awsQuery": "Query",
    "aws.protocols#ec2Query": "Ec2Query",
}
SCALARS = {
    "string": "Str", "enum": "Str", "integer": "Int", "long": "Int", "short": "Int", "byte": "Int",
    "intEnum": "Int", "bigInteger": "Int", "float": "Float", "double": "Float", "bigDecimal": "Float",
    "boolean": "Bool", "timestamp": "Time", "blob": "Blob", "document": "Doc",
}
PRELUDE = {f"smithy.api#{n}": t for n, t in [
    ("String", "string"), ("Integer", "integer"), ("Long", "long"), ("Short", "short"), ("Byte", "byte"),
    ("Float", "float"), ("Double", "double"), ("Boolean", "boolean"), ("Timestamp", "timestamp"),
    ("Blob", "blob"), ("Document", "document"), ("BigInteger", "bigInteger"), ("BigDecimal", "bigDecimal"),
    ("PrimitiveInteger", "integer"), ("PrimitiveLong", "long"), ("PrimitiveBoolean", "boolean"),
    ("PrimitiveFloat", "float"), ("PrimitiveDouble", "double"), ("Unit", "structure"),
]}


def snake(name):
    """`QueueUrl` -> `queue_url`, `SSEKMSKeyId` -> `ssekms_key_id`, `ETag` -> `e_tag` (as aws-sdk-rust names them)."""
    s = re.sub(r"([A-Z]+)([A-Z][a-z])", r"\1_\2", name)
    s = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", s)
    return s.replace("-", "_").lower()


def rs(s):
    return json.dumps(s)


def main():
    ops = []
    for line in open(os.path.join(HERE, "ops.txt")):
        line = line.split("#")[0].split()
        if line:
            ops.append((line[0], line[1]))
    services, shapes, shape_ix, op_rows = [], [], {}, []
    loaded = {}

    def model(name):
        if name not in loaded:
            loaded[name] = json.load(open(os.path.join(MODELS, name + ".json")))["shapes"]
        return loaded[name]

    def service_of(name):
        for i, s in enumerate(services):
            if s["file"] == name:
                return i
        sh = model(name)
        sid, svc = next((k, v) for k, v in sh.items() if v["type"] == "service")
        t = svc.get("traits", {})
        proto = next(PROTOCOLS[k] for k in t if k in PROTOCOLS)
        services.append({
            "file": name, "id": t["aws.api#service"].get("endpointPrefix", name),
            "signing": t.get("aws.auth#sigv4", {}).get("name", name), "protocol": proto,
            "version": svc.get("version", ""), "target": sid.split("#")[1],
        })
        return len(services) - 1

    def shape(file, sid, proto):
        key = (file, sid)
        if key in shape_ix:
            return shape_ix[key]
        sh = model(file)
        if sid in PRELUDE:
            s = {"type": PRELUDE[sid]}
        else:
            s = sh[sid]
        if s["type"] in SCALARS:
            kind = SCALARS[s["type"]]
            if ("scalar", kind) not in shape_ix:
                shape_ix[("scalar", kind)] = len(shapes)
                shapes.append({"kind": kind, "members": [], "item": 0, "key": 0, "item_name": "", "key_name": "",
                               "value_name": ""})
            shape_ix[key] = shape_ix[("scalar", kind)]
            return shape_ix[key]
        ix = len(shapes)
        shape_ix[key] = ix
        row = {"kind": None, "members": [], "item": 0, "key": 0, "item_name": "", "key_name": "", "value_name": ""}
        shapes.append(row)
        ty = s["type"]
        if ty in ("structure", "union"):
            row["kind"] = "Struct"
            for mname, m in s.get("members", {}).items():
                tr = m.get("traits", {})
                loc = "Body"
                if "smithy.api#httpLabel" in tr:
                    loc = "Label"
                elif "smithy.api#httpQuery" in tr:
                    loc = "Query"
                elif "smithy.api#httpHeader" in tr:
                    loc = "Header"
                elif "smithy.api#httpPrefixHeaders" in tr:
                    loc = "Prefix"
                elif "smithy.api#httpPayload" in tr:
                    loc = "Payload"
                elif "smithy.api#httpResponseCode" in tr:
                    loc = "Status"
                elif "smithy.api#httpQueryParams" in tr:
                    loc = "QueryParams"
                http = tr.get("smithy.api#httpQuery") or tr.get("smithy.api#httpHeader") or \
                    tr.get("smithy.api#httpPrefixHeaders") or ""
                xml = tr.get("smithy.api#xmlName", mname)
                if proto in ("Json10", "Json11"):
                    wire_in = wire_out = mname
                elif proto == "RestJson":
                    wire_in = wire_out = tr.get("smithy.api#jsonName", mname)
                elif proto == "Ec2Query":
                    q = tr.get("aws.protocols#ec2QueryName")
                    wire_in = q or (xml[:1].upper() + xml[1:])
                    wire_out = xml
                else:
                    wire_in = wire_out = xml
                row["members"].append({
                    "snake": snake(mname), "wire_in": wire_in, "wire_out": wire_out, "loc": loc, "http": http,
                    "flat": "smithy.api#xmlFlattened" in tr or proto == "Ec2Query",
                    "attr": "smithy.api#xmlAttribute" in tr,
                    "shape": None, "_target": m["target"],
                })
            for mm in row["members"]:
                mm["shape"] = shape(file, mm.pop("_target"), proto)
        elif ty in ("list", "set"):
            row["kind"] = "List"
            mem = s["member"]
            row["item_name"] = mem.get("traits", {}).get("smithy.api#xmlName",
                                                         "item" if proto == "Ec2Query" else "member")
            row["item"] = shape(file, mem["target"], proto)
        elif ty == "map":
            row["kind"] = "Map"
            row["key_name"] = s["key"].get("traits", {}).get("smithy.api#xmlName", "key")
            row["value_name"] = s["value"].get("traits", {}).get("smithy.api#xmlName", "value")
            row["key"] = shape(file, s["key"]["target"], proto)
            row["item"] = shape(file, s["value"]["target"], proto)
        else:
            row["kind"] = SCALARS[ty]
        return ix

    for file, op in ops:
        si = service_of(file)
        svc = services[si]
        sh = model(file)
        pre = next(k.split("#")[0] for k, v in sh.items() if v["type"] == "service")
        o = sh[f"{pre}#{op}"]
        http = o.get("traits", {}).get("smithy.api#http", {"method": "POST", "uri": "/", "code": 200})
        inp = shape(file, o.get("input", {}).get("target", "smithy.api#Unit"), svc["protocol"])
        out = shape(file, o.get("output", {}).get("target", "smithy.api#Unit"), svc["protocol"])
        out_name = sh.get(o.get("output", {}).get("target", ""), {}).get("traits", {}).get("smithy.api#xmlName", "")
        op_rows.append({"service": si, "name": op, "method": http["method"], "uri": http["uri"],
                        "code": http.get("code", 200), "input": inp, "output": out, "out_xml": out_name})

    w = []
    w.append("// Generated by rust/tools/aws_models/gen.py from awslabs/aws-sdk-rust's aws-models at the commit in\n"
             "// fetch.sh (checked by SHA256SUMS). Don't edit: add the operation to ops.txt and generate again.\n"
             "\n"
             "use super::shape::{Kind::*, Loc, Member, Op, Protocol::*, Service, Shape};\n")
    w.append(f"pub static SERVICES: [Service; {len(services)}] = [\n")
    for s in services:
        w.append(f"    Service {{ model: {rs(s['file'])}, prefix: {rs(s['id'])}, signing: {rs(s['signing'])}, "
                 f"protocol: {s['protocol']}, version: {rs(s['version'])}, target: {rs(s['target'])} }},\n")
    w.append("];\n\n")
    w.append(f"pub static OPS: [Op; {len(op_rows)}] = [\n")
    for o in op_rows:
        w.append(f"    Op {{ service: {o['service']}, name: {rs(o['name'])}, method: {rs(o['method'])}, "
                 f"uri: {rs(o['uri'])}, code: {o['code']}, input: {o['input']}, output: {o['output']}, "
                 f"out_xml: {rs(o['out_xml'])} }},\n")
    w.append("];\n\n")
    w.append(f"pub static SHAPES: [Shape; {len(shapes)}] = [\n")
    for i, s in enumerate(shapes):
        if s["kind"] == "Struct":
            ms = ", ".join(
                f"Member {{ snake: {rs(m['snake'])}, wire_in: {rs(m['wire_in'])}, wire_out: {rs(m['wire_out'])}, "
                f"loc: Loc::{m['loc']}, http: {rs(m['http'])}, flat: {str(m['flat']).lower()}, "
                f"attr: {str(m['attr']).lower()}, shape: {m['shape']} }}"
                for m in s["members"])
            w.append(f"    /* {i} */ Shape {{ kind: Struct, members: &[{ms}], item: 0, key: 0, item_name: \"\", "
                     f"key_name: \"\", value_name: \"\" }},\n")
        else:
            w.append(f"    /* {i} */ Shape {{ kind: {s['kind']}, members: &[], item: {s['item']}, key: {s['key']}, "
                     f"item_name: {rs(s['item_name'])}, key_name: {rs(s['key_name'])}, "
                     f"value_name: {rs(s['value_name'])} }},\n")
    w.append("];\n")
    with open(OUT, "w") as f:
        f.write("".join(w))
    print(f"{len(services)} services, {len(op_rows)} operations, {len(shapes)} shapes -> {os.path.normpath(OUT)}")


if __name__ == "__main__":
    sys.exit(main())
