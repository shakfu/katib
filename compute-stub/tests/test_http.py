"""HTTP handling of stub.py, against a server on a free loopback port."""

import base64
import json
import socket
import subprocess
import threading
from http.server import HTTPServer

import pytest

import stub


@pytest.fixture(scope="module")
def port():
    server = HTTPServer(("127.0.0.1", 0), stub.Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield server.server_address[1]
    server.shutdown()
    server.server_close()


def post(port, headers, body=b"", path=b"/v1/run", method=b"POST"):
    """Send raw request bytes and return the status code.

    Raw bytes because http.client sets Content-Length itself.
    """
    with socket.create_connection(("127.0.0.1", port), timeout=5) as s:
        s.sendall(method + b" " + path + b" HTTP/1.1\r\nHost: x\r\n" + headers + b"\r\n" + body)
        return int(s.makefile("rb").readline().split()[1])


def send_json(port, path, body, auth=b""):
    data = json.dumps(body).encode()
    return post(port, auth + b"Content-Length: %d\r\n" % len(data), data, path)


def test_missing_content_length_is_411(port):
    assert post(port, b"") == 411


@pytest.mark.parametrize("value", [b"-1", b"abc", b"+2", b" 2x", b"1_0", b"\xc2\xb2", b""])
def test_malformed_content_length_is_400(port, value):
    assert post(port, b"Content-Length: " + value + b"\r\n", b"{}") == 400


def test_repeated_content_length_is_400(port):
    assert post(port, b"Content-Length: 2\r\nContent-Length: 2\r\n", b"{}") == 400


def test_oversized_content_length_is_413(port):
    assert post(port, b"Content-Length: %d\r\n" % (stub.MAX_BODY + 1)) == 413


def test_valid_content_length_reaches_the_handler(port):
    # An empty notebook: 200 with no cells to run.
    assert post(port, b"Content-Length: 2\r\n", b"{}") == 200


# Token.

@pytest.fixture
def token(monkeypatch):
    monkeypatch.setattr(stub.Handler, "token", "s3cret")


@pytest.mark.parametrize("auth", [
    b"",
    b"Authorization: Bearer wrong\r\n",
    b"Authorization: s3cret\r\n",
    b"Authorization: bearer s3cret\r\n",
    b"Authorization: Bearer s3cret2\r\n",
    b"Authorization: Bearer \r\n",
])
def test_a_wrong_token_is_401(port, token, auth):
    assert send_json(port, b"/v1/run", {}, auth) == 401
    assert send_json(port, b"/v1/render", {}, auth) == 401
    assert post(port, auth, path=b"/v1/catalog", method=b"GET") == 401


def test_the_token_is_checked_before_the_body(port, token):
    assert post(port, b"Content-Length: -1\r\n") == 401


def test_the_right_token_is_accepted(port, token):
    assert send_json(port, b"/v1/run", {}, b"Authorization: Bearer s3cret\r\n") == 200


def test_unknown_paths_are_404_before_the_token(port, token):
    assert send_json(port, b"/v1/nope", {}) == 404
    assert post(port, b"", path=b"/v1/run", method=b"GET") == 404


# Render statuses, with Quarto faked.

@pytest.fixture
def quarto(monkeypatch):
    def run(args, **kw):
        raise AssertionError("quarto must not run")

    monkeypatch.setattr(stub.shutil, "which", lambda name: "/fake/quarto")
    monkeypatch.setattr(stub.subprocess, "run", run)


def note(**over):
    out = {"to": "html", "output": "note.html", "input": "note.qmd",
           "files": {"note.qmd": base64.b64encode(b"# hi").decode()}}
    out.update(over)
    return out


def test_render_without_quarto_is_501(port, monkeypatch):
    monkeypatch.setattr(stub.shutil, "which", lambda name: None)
    assert send_json(port, b"/v1/render", note()) == 501


@pytest.mark.parametrize("body", [
    note(to="pdf"), note(output="../x"), note(input="../x"),
    note(files={"../x": ""}), note(files={"note.qmd": "abc"}), note(files={"note.qmd": "!"}),
    note(output="-dx.yml"), [], "note",
])
def test_an_invalid_render_request_is_400(port, quarto, body):
    assert send_json(port, b"/v1/render", body) == 400


def test_a_failed_render_is_422(port, quarto, monkeypatch):
    monkeypatch.setattr(stub.subprocess, "run",
                        lambda args, **kw: subprocess.CompletedProcess(args, 1, "", "bad"))
    assert send_json(port, b"/v1/render", note()) == 422


def test_a_slow_render_is_504(port, quarto, monkeypatch):
    def run(args, **kw):
        raise subprocess.TimeoutExpired(args, kw["timeout"])

    monkeypatch.setattr(stub.subprocess, "run", run)
    assert send_json(port, b"/v1/render", note()) == 504
