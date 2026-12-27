#!/usr/bin/env python3
"""Reads ios/Fusion.xcodeproj/project.pbxproj (an old-style property list) and fails when an id in it names nothing,
a file it lists is missing, or a plist beside it doesn't parse. Run from ios/ (check.sh does)."""
import os
import plistlib
import re
import sys
import xml.dom.minidom

text = open("Fusion.xcodeproj/project.pbxproj", encoding="utf-8").read()
text = re.sub(r"/\*.*?\*/", "", re.sub(r"^//.*\n", "", text), flags=re.S)
tokens = re.findall(r'"(?:\\.|[^"\\])*"|[{}()=;,]|[^\s{}()=;,"]+', text)
at = 0


def take(want=None):
    global at
    t = tokens[at]
    at += 1
    if want and t != want:
        sys.exit(f"project.pbxproj: expected {want}, found {t} after {' '.join(tokens[at - 6:at - 1])}")
    return t


def value():
    t = take()
    if t == "{":
        out = {}
        while tokens[at] != "}":
            k = value()
            take("=")
            out[k] = value()
            take(";")
        take("}")
        return out
    if t == "(":
        out = []
        while tokens[at] != ")":
            out.append(value())
            if tokens[at] == ",":
                take(",")
        take(")")
        return out
    return t.strip('"')


project = value()
objects = project["objects"]
bad = []


def walk(v):
    if isinstance(v, dict):
        for x in v.values():
            walk(x)
    elif isinstance(v, list):
        for x in v:
            walk(x)
    elif re.fullmatch("[0-9A-F]{24}", v) and v not in objects:
        bad.append(f"project.pbxproj: nothing has the id {v}")


walk(project)
for o in objects.values():
    if o["isa"] == "PBXFileReference" and o["sourceTree"] == "<group>" and not os.path.exists(o["path"]):
        bad.append(f"project.pbxproj lists {o['path']}, which isn't there")
for f in ("app/Info.plist", "keyboard/Info.plist", "Shared.entitlements"):
    with open(f, "rb") as h:
        plistlib.load(h)
xml.dom.minidom.parse("Fusion.xcodeproj/xcshareddata/xcschemes/Fusion.xcscheme")
if bad:
    sys.exit("\n".join(bad))
print(f"Xcode project: {len(objects)} objects, every id and file is there")
