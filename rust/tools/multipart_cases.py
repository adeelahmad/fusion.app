"""What aiohttp's multipart reader gives the upload route (each part's file name, and its bytes) for bodies with
every kind of Content-Disposition the parser knows: written as cases for rust/stores' multipart parser.

    python3.11 -I rust/tools/multipart_cases.py /home/claude/scratch/multipart.json
    MULTIPART_CASES=/home/claude/scratch/multipart.json cargo test --release --lib multipart -- --ignored
"""

import asyncio
import base64
import json
import sys
import warnings
from unittest import mock

from aiohttp import multipart, streams

DISPOSITIONS = [
    'form-data; name="f"; filename="a b.m4a"', 'form-data; name="f"; filename=plain.m4a',
    'form-data; filename="a\\"q\\\\.m4a"', "form-data; filename*=UTF-8''%E2%82%AC%20rate.txt",
    "form-data; filename*=iso-8859-1''%E9t%E9.txt", "form-data; filename*=nope''x.txt",
    "form-data; filename=\"both.txt\"; filename*=utf-8''st%C3%A4r.txt",
    'form-data; filename*0="part"; filename*1="two.txt"', "form-data; filename*0*=utf-8''%C3%A9; filename*1=x.txt",
    'form-data; filename*1="b"; filename*0="a"', 'form-data; filename*0="a"; filename*2="c"',
    'form-data; filename="a;b.txt"', 'form-data; filename="/etc/passwd"', 'form-data; filename="\\\\srv\\x.wav"',
    'form-data; filename="C:\\\\Users\\\\me\\\\y.wav"', 'form-data; filename=""', 'form-data; name="x"',
    'form-data; filename="a"; filename="b"', "form-data; filename=a b.txt", "form data; filename=x", "",
    'form-data; FileName="Upper.txt"', 'form-data; filename="%41%20encoded.txt"', 'form-data;; filename="semi.txt"',
    'form-data; filename="trail.txt";', 'attachment; filename="unicodé.txt"', "form-data; filename*=utf-8'en'%C3%BC.txt",
    "form-data; filename*=utf-8''%FF.txt", 'form-data; filename = "spaced.txt"',
]


async def read(ct, body):
    loop = asyncio.get_running_loop()
    content = streams.StreamReader(mock.Mock(_reading_paused=False), 2 ** 16, loop=loop)
    content.feed_data(body)
    content.feed_eof()
    reader = multipart.MultipartReader({"Content-Type": ct}, content)
    out = []
    while True:
        part = await reader.next()
        if part is None:
            break
        name = getattr(part, "filename", None)
        if isinstance(part, multipart.MultipartReader):
            out.append({"filename": None, "body": None})
            continue
        data = b""
        while True:
            chunk = await part.read_chunk(256 * 1024)
            if not chunk:
                break
            data += chunk
        out.append({"filename": name, "body": base64.b64encode(data).decode()})
    return out


def body_of(parts, boundary="XyZ123"):
    b = b""
    for head, data in parts:
        b += f"--{boundary}\r\n".encode() + head.encode() + b"\r\n\r\n" + data + b"\r\n"
    return b + f"--{boundary}--\r\n".encode()


async def main():
    cases = []
    warnings.simplefilter("ignore")
    for i, disp in enumerate(DISPOSITIONS):
        head = f"Content-Disposition: {disp}" if disp else "Content-Type: text/plain"
        data = f"file {i} \r\n with a line\r\n--not-the-boundary".encode()
        body = body_of([(head, data), ('Content-Disposition: form-data; name="other"', b"v")])
        cases.append({"ct": "multipart/form-data; boundary=XyZ123", "body": body})
    cases.append({"ct": 'multipart/form-data; boundary="Quoted-B"',
                  "body": body_of([('Content-Disposition: form-data; filename="q.txt"', b"q")], "Quoted-B")})
    cases.append({"ct": "multipart/form-data; boundary=XyZ123",
                  "body": b"preamble\r\n" + body_of([('Content-Disposition: form-data; filename="p.txt"', b"")])})
    out = []
    for c in cases:
        try:
            got = await read(c["ct"], c["body"])
        except Exception as e:
            got = f"error {type(e).__name__}"
        out.append({"ct": c["ct"], "body": base64.b64encode(c["body"]).decode(), "parts": got})
    with open(sys.argv[1], "w") as f:
        json.dump(out, f, ensure_ascii=False, indent=1)
    print(f"{len(out)} cases")


asyncio.run(main())
