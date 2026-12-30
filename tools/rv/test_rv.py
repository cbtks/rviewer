"""rv のテスト。HOME などはすべて一時フォルダに向け、実際の設定には触れない。"""
import contextlib
import http.server
import importlib.machinery
import importlib.util
import io
import json
import os
import re
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
RV = os.path.join(HERE, "rv")
TOKEN = "0123456789abcdef" * 4
UNIX = os.name != "nt"
# rviewer が rv を標準入力で渡して実行するときの 1 行
BOOTSTRAP = ('import sys;s=sys.stdin.buffer.read();'
             'exec(compile(s,"rv","exec"),{"__name__":"__main__","RV_SOURCE":s})')


def load_module():
    loader = importlib.machinery.SourceFileLoader("rv_under_test", RV)
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
    with mock.patch.object(sys, "dont_write_bytecode", True):
        loader.exec_module(module)
    return module


def result(text, is_error=False):
    return {"jsonrpc": "2.0", "id": 1, "result": {
        "content": [{"type": "text", "text": text}], "isError": is_error}}


class FakeServer(http.server.ThreadingHTTPServer):
    """受けた要求を覚え、reply が返す (状態, 本文) で応える。"""

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.requests = []
        self.reply = lambda path: (200, result("開きました: " + os.path.basename(path)))
        self.truncate = False

    def handle_error(self, request, client_address):
        pass  # 時間切れのテストでは、相手が先に閉じる


class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.requests.append((self.path, dict(self.headers), body))
        status, reply = self.server.reply(body["params"]["arguments"]["path"])
        data = reply if isinstance(reply, bytes) else json.dumps(reply).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data) + (100 if self.server.truncate else 0)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


class Base(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.tmp = os.path.realpath(temp.name)
        self.conf_dir = os.path.join(self.tmp, "conf")
        self.claude_dir = os.path.join(self.tmp, "claude")
        self.work = os.path.join(self.tmp, "work")
        os.mkdir(self.work)
        self.conf = os.path.join(self.conf_dir, "rv.json")
        self.skill = os.path.join(self.claude_dir, "skills", "rv", "SKILL.md")
        home = os.path.join(self.tmp, "home")
        self.env = dict(os.environ, HOME=home, USERPROFILE=home,
                        APPDATA=os.path.join(self.tmp, "appdata"),
                        RVIEWER_DIR=self.conf_dir, CLAUDE_CONFIG_DIR=self.claude_dir)

    def rv(self, *args, env=None, cwd=None):
        return self.python(["-B", RV] + list(args), env=env, cwd=cwd)

    def python(self, args, stdin=b"", env=None, cwd=None):
        """Python を実行し、出力にトークンや例外の跡が無いことを確かめる。"""
        p = subprocess.run([sys.executable] + args, input=stdin,
                           capture_output=True, env=env or self.env, cwd=cwd or self.work, timeout=60)
        p.out = p.stdout.decode("utf-8").replace("\r\n", "\n")
        p.err = p.stderr.decode("utf-8").replace("\r\n", "\n")
        if os.path.exists(self.conf):
            try:
                token = self.read_config()["token"]
            except (ValueError, KeyError, TypeError):
                token = None
            if isinstance(token, str) and len(token) >= 32:
                self.assertNotIn(token, p.out + p.err)
        self.assertNotIn(TOKEN, p.out + p.err)
        self.assertNotIn("Traceback", p.err)
        return p

    def write(self, path, text):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)

    def read(self, path):
        with open(path, encoding="utf-8") as f:
            return f.read()

    def write_config(self, **values):
        self.write(self.conf, json.dumps(dict({"port": 8765, "token": TOKEN}, **values)))

    def read_config(self):
        return json.loads(self.read(self.conf))


class CommandLineTest(Base):
    def test_help_and_version(self):
        self.assertIn("rv --init", self.rv("-h").out)
        self.assertRegex(self.rv("--version").out, r"^rv \d+\.\d+\.\d+\n$")
        self.assertEqual(self.rv("-V").returncode, 0)

    def test_usage_errors_exit_with_2(self):
        for args in [(), ("",), ("a.md", ""), ("-x",), ("--init", "a.md"), ("--port", "1", "a.md"),
                     ("--init", "--port", "0"), ("--init", "--port", "65536"),
                     ("--init", "--port=x"), ("--init", "--port")]:
            with self.subTest(args=args):
                p = self.rv(*args)
                self.assertEqual(p.returncode, 2)
                self.assertIn("使い方", p.err)
        self.assertFalse(os.path.exists(self.conf))

    def test_old_python_gets_a_message(self):
        code = ("import sys, runpy; sys.version_info = (3, 8, 0); "
                "runpy.run_path(%r, run_name='__main__')" % RV)
        p = subprocess.run([sys.executable, "-B", "-c", code], capture_output=True,
                           env=dict(self.env, PYTHONIOENCODING="utf-8"), timeout=60)
        self.assertEqual(p.returncode, 1)
        self.assertIn("Python 3.9 以上", p.stderr.decode("utf-8"))

    def test_default_extensions_match_rviewer(self):
        source = self.read(os.path.join(
            HERE, "..", "..", "crates", "rviewer-core", "src", "mcp", "policy.rs"))
        table = re.search(r"DEFAULT_EXTENSIONS: &\[&str\] = &\[(.*?)\];", source, re.S).group(1)
        self.assertEqual(load_module().DEFAULT_EXTENSIONS, re.findall(r'"(\.[^"]+)"', table))


@unittest.skipUnless(UNIX and shutil.which("make"), "make が要る")
class MakeTest(Base):
    def make(self, target):
        return subprocess.run(
            ["make", "--no-print-directory", "-C", os.path.join(HERE, "..", ".."), target,
             "PREFIX=" + self.tmp],
            capture_output=True, env=self.env, timeout=60)

    def test_does_not_touch_another_rv(self):
        path = os.path.join(self.tmp, "bin", "rv")
        self.write(path, "#!/bin/sh\n")
        self.assertNotEqual(self.make("install-rv").returncode, 0)
        self.assertEqual(self.make("uninstall-rv").returncode, 0)
        self.assertEqual(self.read(path), "#!/bin/sh\n")

    def test_installs_over_and_removes_its_own_rv(self):
        path = os.path.join(self.tmp, "bin", "rv")
        for _ in range(2):
            self.assertEqual(self.make("install-rv").returncode, 0)
        self.assertEqual(self.read(path), self.read(RV))
        self.assertEqual(self.make("uninstall-rv").returncode, 0)
        self.assertFalse(os.path.exists(path))


class InitTest(Base):
    def test_creates_config_and_prints_advice(self):
        p = self.rv("--init")
        self.assertEqual(p.returncode, 0, p.err)
        config = self.read_config()
        self.assertEqual(config["port"], 8765)
        self.assertRegex(config["token"], r"^[0-9a-f]{64}$")
        self.assertIn(".pdf", config["extensions"])
        for text in [self.conf, "MCP", "permissions.allow", '"Skill(rv)"',
                     "sandbox.excludedCommands", "--init --skill"]:
            self.assertIn(text, p.out)
        if UNIX:
            self.assertIn('"Bash(rv *)"', p.out)
            self.assertIn('"rv *"', p.out)
        self.assertFalse(os.path.exists(self.skill))
        self.assertEqual(os.listdir(self.conf_dir), ["rv.json"])

    def test_keeps_values_and_unknown_keys(self):
        self.write_config(port=1234, extensions=[".zip"], other={"a": "日本語"})
        before = self.read(self.conf)
        self.assertIn("変えていません", self.rv("--init").out)
        self.assertEqual(self.read(self.conf), before)
        self.assertEqual(self.rv("--init", "--port", "2345").returncode, 0)
        self.assertEqual(self.read_config(), {
            "port": 2345, "token": TOKEN, "extensions": [".zip"], "other": {"a": "日本語"}})
        p = self.rv("--init", "--new-token")
        self.assertIn("再接続", p.out)
        config = self.read_config()
        self.assertNotEqual(config["token"], TOKEN)
        self.assertEqual((config["port"], config["extensions"]), (2345, [".zip"]))

    def test_does_not_overwrite_broken_config(self):
        for text in ["{", "[]", '{"token": "short-secret"}', '{"port": "8765"}',
                     '{"extensions": "%s"}' % TOKEN]:
            with self.subTest(text=text):
                self.write(self.conf, text)
                for args in [("--init",), ("a.md",)]:
                    p = self.rv(*args)
                    self.assertEqual(p.returncode, 1)
                    self.assertIn("壊れています", p.err)
                    self.assertNotIn("short-secret", p.err)
                self.assertEqual(self.read(self.conf), text)

    def test_default_location_ignores_xdg_config_home(self):
        env = dict(self.env, RVIEWER_DIR="", XDG_CONFIG_HOME=os.path.join(self.tmp, "xdg"))
        self.assertEqual(self.rv("--init", env=env).returncode, 0)
        base = (os.path.join(env["HOME"], ".config") if UNIX else env["APPDATA"])
        self.assertTrue(os.path.isfile(os.path.join(base, "rviewer", "rv.json")))

    @unittest.skipUnless(UNIX, "unix の権限")
    def test_permissions(self):
        self.rv("--init")
        self.assertEqual(stat.S_IMODE(os.stat(self.conf_dir).st_mode), 0o700)
        self.assertEqual(stat.S_IMODE(os.stat(self.conf).st_mode), 0o600)
        os.chmod(self.conf_dir, 0o755)
        os.chmod(self.conf, 0o644)
        self.rv("--init", "--new-token")
        self.assertEqual(stat.S_IMODE(os.stat(self.conf_dir).st_mode), 0o755)
        self.assertEqual(stat.S_IMODE(os.stat(self.conf).st_mode), 0o600)

    @unittest.skipUnless(UNIX, "unix の権限")
    def test_tightens_permissions_of_unchanged_config(self):
        self.write_config(extensions=[".pdf"])
        before = self.read(self.conf)
        os.chmod(self.conf, 0o640)
        p = self.rv("--init")
        self.assertEqual(p.returncode, 0, p.err)
        self.assertIn("権限を 0600", p.out)
        self.assertEqual(stat.S_IMODE(os.stat(self.conf).st_mode), 0o600)
        self.assertEqual(self.read(self.conf), before)
        self.assertNotIn("権限を 0600", self.rv("--init").out)

    def test_skill_without_terminal(self):
        p = self.rv("--init", "--skill")
        self.assertEqual(p.returncode, 0, p.err)
        text = self.read(self.skill)
        self.assertTrue(text.startswith("---\nname: rv\n"))
        self.assertIn("allowed-tools:", text)
        self.assertIn("SKILL は最新です", self.rv("--init", "--skill").out)
        self.write(self.skill, "mine\n")
        for args, code in [(("--init",), 0), (("--init", "--skill"), 1)]:
            p = self.rv(*args)
            self.assertEqual(p.returncode, code)
            self.assertIn("上書きしません", p.err)
            self.assertEqual(self.read(self.skill), "mine\n")

    def test_skill_goes_to_home_without_claude_config_dir(self):
        env = dict(self.env, CLAUDE_CONFIG_DIR="")
        self.assertEqual(self.rv("--init", "--skill", env=env).returncode, 0)
        self.assertTrue(os.path.isfile(
            os.path.join(env["HOME"], ".claude", "skills", "rv", "SKILL.md")))

    def test_skill_prompts_on_terminal(self):
        rv = load_module()

        def init(answer, *args):
            out = io.StringIO()
            with mock.patch.dict(os.environ, self.env), \
                    mock.patch.object(rv, "is_interactive", return_value=True), \
                    mock.patch.object(rv, "ask", return_value=answer) as ask, \
                    contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
                self.assertEqual(rv.main(["--init"] + list(args)), 0)
            self.assertNotIn(self.read_config()["token"], out.getvalue())
            return ask.call_count

        self.assertEqual(init(False), 1)
        self.assertFalse(os.path.exists(self.skill))
        self.assertEqual(init(False, "--skill"), 0)
        self.assertTrue(os.path.exists(self.skill))
        self.write(self.skill, "mine\n")
        self.assertEqual(init(False, "--skill"), 1)
        self.assertEqual(self.read(self.skill), "mine\n")
        self.assertEqual(init(True), 1)
        self.assertEqual(self.read(self.skill), rv.skill_text())
        os.remove(self.skill)
        self.assertEqual(init(True), 1)
        self.assertTrue(os.path.exists(self.skill))

    def test_skill_text_for_each_os(self):
        rv = load_module()
        linux = rv.skill_text(False)
        self.assertIn("\nallowed-tools: Bash(rv *)\n", linux)
        self.assertIn('\nrv "<ファイルのパス>"\n', linux)
        windows = rv.skill_text(True, r"C:\Users\o'a b\rv")
        self.assertIn('\npython "C:/Users/o\'a b/rv" "<ファイルのパス>"\n', windows)
        self.assertIn("\n  - 'Bash(python \"C:/Users/o''a b/rv\" *)'\n", windows)
        self.assertIn("\n  - 'PowerShell(python \"C:/Users/o''a b/rv\" *)'\n", windows)


class InstallTest(Base):
    def setUp(self):
        super().setUp()
        self.dest = os.path.join(self.env["HOME"], ".local", "bin", "rv")
        with open(RV, "rb") as f:
            self.source = f.read()
        self.mark = load_module().MARK

    def write_bytes(self, path, data):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            f.write(data)

    def read_bytes(self, path):
        with open(path, "rb") as f:
            return f.read()

    def assert_refused(self, p):
        self.assertEqual(p.returncode, 1, p.out)
        self.assertIn("上書きしません", p.err.splitlines()[0])
        self.assertFalse(os.path.exists(self.conf))
        self.assertFalse(os.path.exists(self.skill))

    def test_mark_is_first_line_of_doc_and_makefile(self):
        self.assertEqual(load_module().__doc__.splitlines()[0], self.mark)
        makefile = self.read(os.path.join(HERE, "..", "..", "Makefile"))
        self.assertIn("\nRV_MARK := %s\n" % self.mark, makefile)

    def test_installs_and_initializes(self):
        p = self.rv("--install")
        self.assertEqual(p.returncode, 0, p.err)
        self.assertEqual(self.read_bytes(self.dest), self.source)
        self.assertEqual(os.listdir(os.path.dirname(self.dest)), ["rv"])
        self.assertTrue(os.path.isfile(self.conf))
        self.assertTrue(os.path.isfile(self.skill))
        # 置いた rv の出力が、親の出力の後に続く
        self.assertLess(p.out.index("rv を置きました"), p.out.index("設定を作りました"))
        if UNIX:
            self.assertEqual(stat.S_IMODE(os.stat(self.dest).st_mode), 0o755)
        else:
            self.assertIn(self.dest.replace("\\", "/"), self.read(self.skill))

    def test_runs_from_stdin_and_installed_rv_works_alone(self):
        p = self.python(["-I", "-B", "-c", BOOTSTRAP, "--install"], stdin=self.source)
        self.assertEqual(p.returncode, 0, p.err)
        self.assertEqual(self.read_bytes(self.dest), self.source)
        self.assertTrue(os.path.isfile(self.skill))
        p = self.python(["-B", self.dest, "--init"])
        self.assertEqual(p.returncode, 0, p.err)
        self.assertIn("変えていません", p.out)

    def test_old_python_is_explained_in_utf8(self):
        code = "import sys;sys.version_info=(3,8,0);" + BOOTSTRAP.replace("import sys;", "")
        p = self.python(["-X", "utf8=0", "-c", code, "--install"], stdin=self.source,
                        env=dict(self.env, PYTHONIOENCODING="ascii:backslashreplace"))
        self.assertEqual(p.returncode, 1)
        self.assertEqual(p.err, "rv: Python 3.9 以上が必要です (今は 3.8)\n")
        self.assertFalse(os.path.exists(self.dest))

    def test_second_run_writes_nothing(self):
        self.assertEqual(self.rv("--install").returncode, 0)
        config = self.read(self.conf)
        os.utime(self.dest, (1000000, 1000000))
        p = self.rv("--install")
        self.assertEqual(p.returncode, 0, p.err)
        self.assertIn("rv は最新です", p.out)
        self.assertEqual(os.stat(self.dest).st_mtime, 1000000)
        self.assertEqual(self.read(self.conf), config)

    @unittest.skipUnless(UNIX, "unix の権限")
    def test_adds_execute_permission(self):
        self.write_bytes(self.dest, self.source)
        os.chmod(self.dest, 0o644)
        self.assertEqual(self.rv("--install").returncode, 0)
        self.assertEqual(stat.S_IMODE(os.stat(self.dest).st_mode), 0o755)

    def test_replaces_old_rv(self):
        self.write_bytes(self.dest, ('#!/usr/bin/env python3\n"""%s"""\n' % self.mark).encode())
        p = self.rv("--install")
        self.assertEqual(p.returncode, 0, p.err)
        self.assertEqual(self.read_bytes(self.dest), self.source)

    def test_keeps_another_file(self):
        large = self.mark.encode() + b"x" * (1024 * 1024)
        for data in [b"#!/bin/sh\n", b"\x7fELF\xff\x00", large]:
            with self.subTest(data=data[:8]):
                self.write_bytes(self.dest, data)
                self.assert_refused(self.rv("--install"))
                self.assertEqual(self.read_bytes(self.dest), data)

    def test_keeps_a_folder(self):
        os.makedirs(self.dest)
        self.assert_refused(self.rv("--install"))
        self.assertEqual(os.listdir(self.dest), [])

    def test_reports_os_error(self):
        self.write(os.path.join(self.env["HOME"], ".local"), "")
        p = self.rv("--install")
        self.assertEqual(p.returncode, 1)
        self.assertIn("置けません", p.err)
        self.assertFalse(os.path.exists(self.conf))

    @unittest.skipUnless(UNIX, "FIFO")
    def test_does_not_block_on_fifo(self):
        os.makedirs(os.path.dirname(self.dest))
        os.mkfifo(self.dest)
        self.assert_refused(self.rv("--install"))
        self.assertTrue(stat.S_ISFIFO(os.stat(self.dest).st_mode))

    @unittest.skipUnless(UNIX, "unix のリンク")
    def test_keeps_broken_and_foreign_links(self):
        os.makedirs(os.path.dirname(self.dest))
        other = os.path.join(self.tmp, "other")
        for target in [os.path.join(self.tmp, "missing"), other]:
            with self.subTest(target=target):
                self.write(other, "mine\n")
                if os.path.islink(self.dest):
                    os.remove(self.dest)
                os.symlink(target, self.dest)
                self.assert_refused(self.rv("--install"))
                self.assertEqual(os.readlink(self.dest), target)
                self.assertEqual(self.read(other), "mine\n")
                self.assertFalse(os.path.exists(os.path.join(self.tmp, "missing")))

    @unittest.skipUnless(UNIX, "unix のリンク")
    def test_keeps_link_to_this_rv(self):
        target = os.path.join(self.tmp, "repo", "rv")
        data = self.source + b"# old\n"
        self.write_bytes(target, data)
        os.makedirs(os.path.dirname(self.dest))
        os.symlink(target, self.dest)
        p = self.rv("--install")
        self.assertEqual(p.returncode, 0, p.err)
        self.assertEqual(os.readlink(self.dest), target)
        self.assertEqual(self.read_bytes(target), data)
        self.assertTrue(os.path.isfile(self.skill))

    def test_keeps_different_skill_and_exits_with_1(self):
        self.write(self.skill, "mine\n")
        p = self.rv("--install")
        self.assertEqual(p.returncode, 1)
        self.assertIn("上書きしません", p.err)
        self.assertEqual(self.read(self.skill), "mine\n")
        self.assertEqual(self.read_bytes(self.dest), self.source)
        self.assertTrue(os.path.isfile(self.conf))

    def test_takes_nothing_else(self):
        for args in [("a.md",), ("--init",), ("--skill",), ("--new-token",), ("--port", "1")]:
            with self.subTest(args=args):
                p = self.rv("--install", *args)
                self.assertEqual(p.returncode, 2)
                self.assertIn("使い方", p.err)
        self.assertFalse(os.path.exists(self.dest))


class OpenTest(Base):
    def setUp(self):
        super().setUp()
        self.server = FakeServer()
        thread = threading.Thread(target=self.server.serve_forever, args=(0.05,))
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.port = self.server.server_address[1]
        self.write_config(port=self.port, extensions=[".zip"])

    def sent_paths(self):
        return [body["params"]["arguments"]["path"] for _, _, body in self.server.requests]

    def test_request(self):
        env = dict(self.env, HTTP_PROXY="http://127.0.0.1:1", http_proxy="http://127.0.0.1:1")
        p = self.rv("a.md", env=env)
        self.assertEqual((p.returncode, p.out, p.err), (0, "開きました: a.md\n", ""))
        (url, headers, body), = self.server.requests
        self.assertEqual(url, "/mcp")
        self.assertEqual(headers["Host"], "127.0.0.1:%d" % self.port)
        self.assertEqual(headers["Authorization"], "Bearer " + TOKEN)
        self.assertEqual(headers["Accept"], "application/json, text/event-stream")
        self.assertEqual(headers["Content-Type"], "application/json")
        self.assertEqual(headers["MCP-Protocol-Version"], "2026-07-28")
        self.assertEqual((headers["Mcp-Method"], headers["Mcp-Name"]), ("tools/call", "open_file"))
        self.assertEqual(body["method"], "tools/call")
        self.assertEqual(body["params"]["name"], "open_file")
        self.assertEqual(body["params"]["arguments"],
                         {"path": os.path.join(self.work, "a.md"), "extensions": [".zip"]})
        meta = body["params"]["_meta"]
        self.assertEqual(meta["io.modelcontextprotocol/protocolVersion"], "2026-07-28")
        self.assertIn("io.modelcontextprotocol/clientCapabilities", meta)

    def test_multiple_and_relative_paths(self):
        absolute = os.path.join(self.tmp, "x.md")
        p = self.rv("空白 と 日本語.md", absolute, "--", "-a.md", "-h")
        self.assertEqual(p.returncode, 0, p.err)
        self.assertEqual(self.sent_paths(), [
            os.path.join(self.work, "空白 と 日本語.md"), absolute,
            os.path.join(self.work, "-a.md"), os.path.join(self.work, "-h")])
        self.assertEqual(len(p.out.splitlines()), 4)

    @unittest.skipUnless(UNIX, "unix のリンクとファイル名")
    def test_keeps_dot_dot_and_links(self):
        os.mkdir(os.path.join(self.tmp, "real"))
        os.symlink(os.path.join(self.tmp, "real"), os.path.join(self.work, "link"))
        self.rv("link/../a.md")
        self.rv("b.md", cwd=os.path.join(self.work, "link"),
                env=dict(self.env, PWD=os.path.join(self.work, "link")))
        self.assertEqual(self.sent_paths(), [
            self.work + "/link/../a.md", os.path.join(self.tmp, "real", "b.md")])

    @unittest.skipUnless(sys.platform.startswith("linux"), "UTF-8 でない名前")
    def test_undecodable_name(self):
        p = self.rv(b"\xff.md", "a.md")
        self.assertEqual(p.returncode, 1)
        self.assertIn("UTF-8 でないファイル名", p.err)
        self.assertEqual(len(self.server.requests), 1)

    def test_output_is_utf8_in_any_locale(self):
        env = dict(self.env, LANG="C", LC_ALL="C", PYTHONIOENCODING="ascii")
        p = self.rv("日本語.md", env=env)
        self.assertEqual((p.returncode, p.out), (0, "開きました: 日本語.md\n"), p.err)

    def test_refusal_goes_to_stderr_and_others_continue(self):
        self.server.reply = lambda path: (
            (200, result("開けない種類です", True)) if path.endswith(".exe") else (200, result("ok")))
        p = self.rv("a.exe", "b.md")
        self.assertEqual((p.returncode, p.out, p.err), (1, "ok\n", "開けない種類です\n"))

    def test_http_errors(self):
        for status, text, count in [(401, "再接続", 1), (403, "403", 1), (500, "HTTP 500", 2)]:
            with self.subTest(status=status):
                self.server.requests.clear()
                self.server.reply = lambda path: (status, b"secret " + TOKEN.encode())
                p = self.rv("a.md", "b.md")
                self.assertEqual(p.returncode, 1)
                self.assertIn(text, p.err)
                self.assertEqual(len(self.server.requests), count)

    def test_bad_responses(self):
        error = {"jsonrpc": "2.0", "id": 1, "error": {"code": -32602, "message": "bad " + TOKEN}}
        for body, text in [(error, "bad ***"), (b"not json", "解釈できません"),
                           (b"event: message\ndata: {}\n\n", "解釈できません"),
                           (b"[]", "解釈できません"), ({"result": {}}, "解釈できません")]:
            with self.subTest(body=body):
                self.server.reply = lambda path: (200, body)
                p = self.rv("a.md")
                self.assertEqual(p.returncode, 1)
                self.assertIn(text, p.err)

    def test_response_cut_midway(self):
        self.server.truncate = True
        p = self.rv("a.md")
        self.assertEqual(p.returncode, 1)
        self.assertIn("途中で切れた", p.err)

    def test_timeout(self):
        rv = load_module()
        release = threading.Event()
        self.addCleanup(release.set)

        def slow(path):
            release.wait(10)
            return 200, result("late")

        self.server.reply = slow
        err = io.StringIO()
        with mock.patch.dict(os.environ, self.env), mock.patch.object(rv, "TIMEOUT", 0.2), \
                contextlib.redirect_stderr(err):
            self.assertEqual(rv.main([os.path.join(self.work, "a.md")]), 1)
        release.set()
        self.assertIn("応答がありません", err.getvalue())

    def test_connection_refused_is_reported_once(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        self.write_config(port=port)
        p = self.rv("a.md", "b.md")
        self.assertEqual(p.returncode, 1)
        self.assertEqual(p.err.count("接続できません"), 1)

    def test_missing_config(self):
        os.remove(self.conf)
        p = self.rv("a.md")
        self.assertEqual(p.returncode, 1)
        self.assertIn("--init", p.err)
        self.assertEqual(self.server.requests, [])


if __name__ == "__main__":
    unittest.main()
