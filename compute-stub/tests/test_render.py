"""render()'s request checks and Quarto command line, with Quarto faked."""

import base64
import subprocess
from pathlib import Path

import pytest

import stub


def b64(text):
    return base64.b64encode(text.encode()).decode()


def request(**over):
    out = {"to": "html", "output": "note.html", "input": "note.qmd",
           "files": {"note.qmd": b64("# hi"), "meta.yml": b64("title: x")}}
    out.update(over)
    return out


@pytest.fixture
def quarto(monkeypatch):
    """A fake `quarto` that records each call and writes its output file."""
    calls = []

    def run(args, cwd, **kwargs):
        cwd = Path(cwd)
        root = next(p for p in [cwd, *cwd.parents] if p.name.startswith("katib-render-"))
        files = {p.relative_to(root).as_posix(): p.read_text()
                 for p in root.rglob("*") if p.is_file()}
        calls.append({"args": args, "cwd": cwd, "kwargs": kwargs, "files": files})
        (cwd / args[args.index("--output") + 1]).write_bytes(b"rendered")
        return subprocess.CompletedProcess(args, 0, "", "")

    monkeypatch.setattr(stub.shutil, "which", lambda name: "/fake/quarto")
    monkeypatch.setattr(stub.subprocess, "run", run)
    return calls


def test_without_quarto_is_unavailable(monkeypatch):
    monkeypatch.setattr(stub.shutil, "which", lambda name: None)
    with pytest.raises(stub.Unavailable):
        stub.render(request())


def test_renders_with_no_execute(quarto):
    assert stub.render(request()) == b"rendered"
    [call] = quarto
    assert call["args"] == ["/fake/quarto", "render", "./note.qmd", "--to", "html",
                            "--output", "note.html", "--no-execute"]
    assert call["files"] == {"note.qmd": "# hi", "meta.yml": "title: x"}
    assert call["kwargs"]["timeout"] == stub.RENDER_TIMEOUT
    assert call["kwargs"]["stdin"] == subprocess.DEVNULL


def test_runs_in_the_input_folder(quarto):
    stub.render(request(input="sub/note.qmd",
                        files={"sub/note.qmd": b64("# hi"), "pic.png": b64("p")}))
    [call] = quarto
    assert call["cwd"].name == "sub"
    assert call["args"][2] == "./note.qmd"
    assert call["files"] == {"sub/note.qmd": "# hi", "pic.png": "p"}


def test_embed_resources_and_metadata_file(quarto):
    stub.render(request(embed_resources=True, metadata_file="meta.yml"))
    args = quarto[0]["args"]
    assert args[-4:] == ["--no-execute", "--embed-resources", "--metadata-file",
                         str(quarto[0]["cwd"] / "meta.yml")]


@pytest.mark.parametrize("to", [None, "pdf", "HTML", "html --lua-filter x.lua"])
def test_refuses_unoffered_formats(quarto, to):
    with pytest.raises(ValueError, match="format"):
        stub.render(request(to=to))


@pytest.mark.parametrize("output", ["", ".html", "../note.html", "a/b.html", "a b.html",
                                    "x\n", "-", "-draft.html", "--help", "-dx.yml"])
def test_refuses_unsafe_output_names(quarto, output):
    with pytest.raises(ValueError, match="output name"):
        stub.render(request(output=output))


@pytest.mark.parametrize("rel", ["../x", "/etc/x", "C:x", "", "a/../../x"])
def test_refuses_files_outside_the_bundle(quarto, rel):
    with pytest.raises(ValueError, match="outside the bundle"):
        stub.render(request(files={"note.qmd": b64("# hi"), rel: b64("x")}))


@pytest.mark.parametrize("input", [None, "missing.qmd", "../note.qmd", ".", "sub"])
def test_refuses_a_missing_input(quarto, input):
    with pytest.raises(ValueError, match="no such input"):
        stub.render(request(input=input, files={"note.qmd": b64("#"), "sub/a": b64("")}))


@pytest.mark.parametrize("metadata", ["missing.yml", "../meta.yml", "", "."])
def test_refuses_a_missing_metadata_file(quarto, metadata):
    with pytest.raises(ValueError, match="no such metadata file"):
        stub.render(request(metadata_file=metadata))


@pytest.mark.parametrize("data", ["abc", "!", "aGk=!", "aGk=\n", "aG k="])
def test_refuses_bad_base64(quarto, data):
    with pytest.raises(ValueError):
        stub.render(request(files={"note.qmd": data}))
    assert quarto == []


def test_a_failed_render_reports_the_last_15_lines(monkeypatch):
    log = "\n".join(f"line {i}" for i in range(20))
    monkeypatch.setattr(stub.shutil, "which", lambda name: "/fake/quarto")
    monkeypatch.setattr(stub.subprocess, "run",
                        lambda args, **kw: subprocess.CompletedProcess(args, 1, "", log))
    with pytest.raises(RuntimeError) as e:
        stub.render(request())
    assert str(e.value).splitlines() == ["quarto failed: line 5"] + [
        f"line {i}" for i in range(6, 20)]
