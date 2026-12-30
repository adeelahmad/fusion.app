#!/usr/bin/env python3
"""A Bitwarden server with one invented account, small enough to read: just what `bw login`, `bw sync` and `bw unlock`
ask of a server (for rust/tools/logins_e2e.py). The vault's items are locked with Bitwarden's own scheme (PBKDF2, HKDF,
AES-256-CBC with HMAC-SHA256, RSA for the account's key pair), so the real `bw` opens them. Never for anything real."""
import base64
import datetime
import hashlib
import hmac
import json
import os
import ssl
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs

from cryptography import x509
from cryptography.hazmat.primitives import hashes, padding, serialization
from cryptography.hazmat.primitives.asymmetric import ec, rsa
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives.kdf.hkdf import HKDFExpand
from cryptography.x509.oid import NameOID

ROUNDS = 600_000
WHO = "3f0c9a1b-2d4e-4f60-8a7b-9c0d1e2f3a4b"
NOW = "2026-12-30T00:00:00.000Z"


def b64(b):
    return base64.b64encode(b).decode()


def locked(data, key):
    """Bitwarden's `2.<iv>|<data>|<mac>` with a 64-byte key."""
    if isinstance(data, str):
        data = data.encode()
    iv = os.urandom(16)
    pad = padding.PKCS7(128).padder()
    enc = Cipher(algorithms.AES(key[:32]), modes.CBC(iv)).encryptor()
    ct = enc.update(pad.update(data) + pad.finalize()) + enc.finalize()
    return f"2.{b64(iv)}|{b64(ct)}|{b64(hmac.new(key[32:], iv + ct, 'sha256').digest())}"


def token(email):
    part = lambda v: base64.urlsafe_b64encode(json.dumps(v).encode()).decode().rstrip("=")
    now = int(time.time())
    return ".".join([part({"alg": "none", "typ": "JWT"}), part({
        "sub": WHO, "nbf": now, "exp": now + 7200, "iss": "http://localhost", "email": email, "name": "Nadia", "premium": True,
        "email_verified": True, "sstamp": "x", "device": "x", "scope": ["api", "offline_access"], "amr": ["Application"]}), "x"])


class Server:
    """`items`: `{id, name, user, password, sites: [(address, how)], totp, asks}`."""

    def __init__(self, email, master, items):
        self.email = email
        stem = hashlib.pbkdf2_hmac("sha256", master.encode(), email.encode(), ROUNDS)
        self.proof = b64(hashlib.pbkdf2_hmac("sha256", stem, master.encode(), 1))
        grown = b"".join(HKDFExpand(hashes.SHA256(), 32, w).derive(stem) for w in (b"enc", b"mac"))
        user = os.urandom(64)
        pair = rsa.generate_private_key(public_exponent=65537, key_size=2048)
        self.key = locked(user, grown)
        self.private = locked(pair.private_bytes(serialization.Encoding.DER, serialization.PrivateFormat.PKCS8,
                                                 serialization.NoEncryption()), user)
        public = pair.public_key().public_bytes(serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo)
        self.keys = {"publicKeyEncryptionKeyPair": {"wrappedPrivateKey": self.private, "publicKey": b64(public), "signedPublicKey": None},
                     "signatureKeyPair": None, "securityState": None}
        self.items = [self.item(i, user) for i in items]
        self.asked = []
        self.http = None

    @staticmethod
    def item(i, key):
        lock = lambda t: None if t is None else locked(t, key)
        uris = [{"uri": lock(u), "match": how, "uriChecksum": lock(b64(hashlib.sha256(u.encode()).digest()))} for u, how in i.get("sites", [])]
        return {"object": "cipherDetails", "id": i["id"], "type": 1, "name": lock(i["name"]), "notes": None, "favorite": False,
                "organizationId": None, "folderId": None, "collectionIds": [], "edit": True, "viewPassword": True,
                "permissions": {"delete": True, "restore": True}, "organizationUseTotp": True, "key": None, "fields": None,
                "revisionDate": NOW, "creationDate": NOW, "deletedDate": None, "reprompt": 1 if i.get("asks") else 0,
                "login": {"username": lock(i.get("user")), "password": lock(i.get("password")), "totp": lock(i.get("totp")),
                          "uris": uris, "passwordRevisionDate": None, "fido2Credentials": None, "autofillOnPageLoad": None}}

    def profile(self):
        return {"object": "profile", "id": WHO, "name": "Nadia", "email": self.email, "emailVerified": True, "premium": True,
                "premiumFromOrganization": False, "culture": "en-US", "twoFactorEnabled": False, "key": self.key,
                "privateKey": self.private, "accountKeys": self.keys, "securityStamp": "x", "forcePasswordReset": False, "usesKeyConnector": False,
                "organizations": [], "providers": [], "providerOrganizations": [], "avatarColor": None, "creationDate": NOW}

    def unlocking(self):
        kdf = {"KdfType": 0, "Iterations": ROUNDS, "Memory": None, "Parallelism": None}
        return {"HasMasterPassword": True, "Object": "userDecryptionOptions", "MasterPasswordUnlock": {
            "Kdf": kdf, "MasterKeyEncryptedUserKey": self.key, "MasterKeyWrappedUserKey": self.key, "Salt": self.email}}

    def answer(self, method, path, body):
        path = path.split("?")[0]
        kdf = {"kdf": 0, "kdfIterations": ROUNDS, "kdfMemory": None, "kdfParallelism": None}
        if path.endswith(("/prelogin", "/prelogin/password")):
            return 200, {**kdf, "kdfSettings": {"kdfType": 0, "iterations": ROUNDS}, "salt": self.email}
        if path == "/identity/connect/token":
            if b"grant_type=password" in body:
                if parse_qs(body.decode()).get("password") != [self.proof]:
                    return 400, {"error": "invalid_grant", "error_description": "invalid_username_or_password",
                                 "ErrorModel": {"Message": "Username or password is incorrect. Try again.", "Object": "error"}}
            return 200, {"access_token": token(self.email), "expires_in": 7200, "token_type": "Bearer", "refresh_token": "again",
                         "scope": "api offline_access", "Key": self.key, "PrivateKey": self.private, "AccountKeys": self.keys, "Kdf": 0,
                         "KdfIterations": ROUNDS, "ResetMasterPassword": False, "ForcePasswordReset": False,
                         "MasterPasswordPolicy": {"Object": "masterPasswordPolicy"}, "UserDecryptionOptions": self.unlocking()}
        if path == "/api/sync":
            unlock = self.unlocking()["MasterPasswordUnlock"]
            return 200, {"object": "sync", "profile": self.profile(), "folders": [], "collections": [], "policies": [],
                         "ciphers": self.items, "sends": [], "domains": {"equivalentDomains": [], "globalEquivalentDomains": []},
                         "userDecryption": {"masterPasswordUnlock": {
                             "kdf": {"kdfType": 0, "iterations": ROUNDS}, "masterKeyEncryptedUserKey": self.key, "masterKeyWrappedUserKey": self.key, "salt": self.email}}}
        if path == "/api/accounts/revision-date":
            return 200, int(time.time() * 1000)
        if path == "/api/accounts/profile":
            return 200, self.profile()
        if path == "/api/config":
            return 200, {"object": "config", "version": "2026.11.0", "gitHash": "x", "server": None, "environment": {}, "featureStates": {}}
        if path == "/api/accounts/key-management/user-key-id":
            return 200, {}
        return 404, {"message": "Not found", "object": "error"}

    def start(self, work):
        """Its address, and the certificate to trust it by (`bw` speaks only https), made for this run in `work`."""
        me = self
        key = ec.generate_private_key(ec.SECP256R1())
        name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "localhost")])
        day = datetime.timedelta(days=1)
        today = datetime.datetime.now(datetime.timezone.utc)
        cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
                .serial_number(x509.random_serial_number()).not_valid_before(today - day).not_valid_after(today + day)
                .add_extension(x509.SubjectAlternativeName([x509.DNSName("localhost")]), False)
                .add_extension(x509.BasicConstraints(ca=True, path_length=None), True).sign(key, hashes.SHA256()))
        crt, pem = Path(work) / "fake-bitwarden.crt", Path(work) / "fake-bitwarden.pem"
        crt.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
        pem.write_bytes(crt.read_bytes() + key.private_bytes(
            serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do(self):
                body = self.rfile.read(int(self.headers.get("content-length") or 0))
                code, v = me.answer(self.command, self.path, body)
                me.asked.append((self.command, self.path, code))
                out = json.dumps(v).encode()
                self.send_response(code)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(out)))
                self.end_headers()
                self.wfile.write(out)

            do_GET = do_POST = do_PUT = do

            def log_message(self, *_):
                pass

        self.http = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(pem)
        self.http.socket = tls.wrap_socket(self.http.socket, server_side=True)
        threading.Thread(target=self.http.serve_forever, daemon=True).start()
        return f"https://localhost:{self.http.server_port}", crt
