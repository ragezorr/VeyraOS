#!/usr/bin/python
"""One explicit password attempt against greetd/PAM, never host auth in preview.

No password in arguments/environment/files/logs. Greetd selects the user,
opens PAM, and starts only the exact installed desktop command on success.
"""
import json
import os
import pwd
import re
import socket
import stat
import struct
import sys

CONFIG = "/etc/veyra/greeter.conf"
SESSION = "/opt/veyra/bin/veyra-session"
MAX_MESSAGE = 16384


class AuthenticationFailed(Exception):
    pass


def configured_account():
    if os.geteuid() == 0 or pwd.getpwuid(os.geteuid()).pw_name != "veyra-greeter":
        raise RuntimeError("not greeter account")
    fd = os.open(CONFIG, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as f:
        meta = os.fstat(f.fileno())
        if not stat.S_ISREG(meta.st_mode) or meta.st_uid != 0 or meta.st_mode & 0o022 or meta.st_size > 256:
            raise RuntimeError("invalid config")
        parts = f.read(257).decode().splitlines()
    if len(parts) != 2 or not re.fullmatch(r"[a-z][a-z0-9_-]{0,31}", parts[0]):
        raise RuntimeError("invalid user")
    if pwd.getpwnam(parts[0]).pw_uid != 1000:
        raise RuntimeError("invalid user")
    return parts[0]


def read_exact(sock, count):
    result = bytearray()
    while len(result) < count:
        b = sock.recv(count - len(result))
        if not b:
            raise RuntimeError("disconnected")
        result.extend(b)
    return result


def exchange(sock, req):
    payload = bytearray(json.dumps(req, ensure_ascii=False, separators=(",", ":")).encode())
    try:
        if not 0 < len(payload) <= MAX_MESSAGE:
            raise RuntimeError("invalid request")
        sock.sendall(struct.pack("=I", len(payload)))
        sock.sendall(payload)
    finally:
        payload[:] = b"\0" * len(payload)
    size, = struct.unpack("=I", read_exact(sock, 4))
    if not 0 < size <= MAX_MESSAGE:
        raise RuntimeError("invalid response")
    response = json.loads(read_exact(sock, size))
    if not isinstance(response, dict):
        raise RuntimeError("invalid response")
    return response


def auth(sock, username, secret):
    if not secret or len(secret) > 256 or b"\0" in secret:
        raise AuthenticationFailed()
    response = exchange(sock, {"type":"create_session", "username":username})
    used = False
    started = False
    try:
        for _ in range(12):
            kind = response.get("type")
            if kind == "error":
                if response.get("error_type") == "auth_error":
                    raise AuthenticationFailed()
                raise RuntimeError("PAM unavailable")
            if kind == "success":
                # This configuration is the password-protected account.
                # Unexpected passwordless success is never accepted.
                if not used:
                    raise RuntimeError("missing secret prompt")
                response = exchange(sock, {"type":"start_session", "cmd":[SESSION],
                    "env":["XDG_SESSION_TYPE=wayland","XDG_CURRENT_DESKTOP=Veyra","XDG_SESSION_DESKTOP=Veyra"]})
                if response.get("type") != "success":
                    raise RuntimeError("session not started")
                started = True
                return
            if kind != "auth_message":
                raise RuntimeError("unknown PAM response")
            prompt = response.get("auth_message_type")
            if prompt == "secret" and not used:
                used = True
                response = exchange(sock, {"type":"post_auth_message_response","response":secret.decode("utf-8")})
            elif prompt in ("info", "error"):
                response = exchange(sock, {"type":"post_auth_message_response","response":None})
            else:
                # No echo-mode password, unknown prompt, second factor
                # or password-change flow accepted by this simple greeter.
                raise RuntimeError("unsupported PAM conversation")
        raise RuntimeError("too many PAM prompts")
    finally:
        if not started:
            try:
                exchange(sock, {"type":"cancel_session"})
            except Exception:
                pass


def main():
    secret = bytearray(sys.stdin.buffer.read(257))
    try:
        user = configured_account()
        path = os.environ.get("GREETD_SOCK")
        if not path or not os.path.isabs(path):
            return 2
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
            sock.settimeout(8)
            sock.connect(path)
            # Never send credentials to a substituted unprivileged socket.
            _, peer_uid, _ = struct.unpack("3i", sock.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
            if peer_uid != 0:
                return 2
            auth(sock,user,secret)
        return 0
    except AuthenticationFailed:
        return 1
    except Exception:
        return 2
    finally:
        secret[:] = b"\0" * len(secret)


if __name__ == "__main__":
    sys.exit(main())
