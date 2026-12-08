#!/usr/bin/env python3
"""Native Linux/macOS C-to-Nia static archive and direct-object checks."""
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import traceback

SOURCE = Path(os.environ["SOURCE_ROOT"]).resolve()
OUT = Path(os.environ["OUT_ROOT"]).resolve()
TARGET = os.environ["TARGET"]
EDITION = os.environ["EDITION"]
EXPECTED = os.environ["EXPECTED_SHA"]
PREFIX = Path(os.environ["LLVM_SYS_231_PREFIX"]).resolve()
FIXTURES = Path(__file__).resolve().parent
OUT.mkdir(parents=True, exist_ok=True)
RESULTS = []
COMMANDS = []


def record(name, passed, detail):
	RESULTS.append({"name": name, "passed": bool(passed), "detail": str(detail)})
	print("[{}] {}: {}".format("passed" if passed else "failed", name, detail), flush=True)


def tool(name):
	candidate = PREFIX / "bin" / name
	if candidate.is_file():
		return str(candidate)
	resolved = shutil.which(name)
	if resolved:
		return resolved
	raise RuntimeError("Tool not found: {} (LLVM prefix {})".format(name, PREFIX))


def command(name, args, timeout=300, cwd=None):
	args = [str(arg) for arg in args]
	info = {"name": name, "argv": args, "cwd": str(cwd or SOURCE), "timeout_seconds": timeout}
	try:
		result = subprocess.run(args, shell=False, cwd=str(cwd or SOURCE), timeout=timeout,
			stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, errors="replace")
		stdout, stderr, code = result.stdout, result.stderr, result.returncode
		info.update({"exit_code": code, "timed_out": False})
	except subprocess.TimeoutExpired as error:
		stdout = error.stdout or b""
		stderr = error.stderr or b""
		if isinstance(stdout, bytes):
			stdout = stdout.decode("utf-8", "replace")
		if isinstance(stderr, bytes):
			stderr = stderr.decode("utf-8", "replace")
		code = None
		info.update({"exit_code": None, "timed_out": True})
	except OSError as error:
		stdout, stderr, code = "", str(error), None
		info.update({"exit_code": None, "timed_out": False, "spawn_error": str(error)})
	(OUT / (name + ".stdout.log")).write_text(stdout, encoding="utf-8")
	(OUT / (name + ".stderr.log")).write_text(stderr, encoding="utf-8")
	(OUT / (name + ".json")).write_text(json.dumps(info, indent=2), encoding="utf-8")
	COMMANDS.append(info)
	if code != 0:
		raise RuntimeError("{}: exit {}, timeout {}; see command logs".format(name, code, info.get("timed_out")))
	return stdout


def symbols(text, darwin):
	found = set()
	for line in text.splitlines():
		parts = line.split()
		# llvm-nm -P emits 'symbol type value size'; file headers lack a type.
		if len(parts) >= 2 and len(parts[1]) == 1 and parts[1].isalpha():
			name = parts[0]
			if darwin and name.startswith("_"):
				name = name[1:]
			found.add(name)
	return found


def inspect(name, paths, arch, readobj):
	text = command(name + "-headers", [readobj, "--file-headers", *paths])
	command(name + "-file", ["file", *paths])
	architectures = re.findall(r"\b(?:Arch|Architecture):\s*([^\s,]+)", text, re.IGNORECASE)
	if len(architectures) < len(paths) or any(value.lower() != arch for value in architectures):
		raise RuntimeError("{}: unexpected header architectures {!r}, expected {}".format(name, architectures, arch))
	record(name + "-architecture", True, "{} files: {}".format(len(paths), arch))


def run_mode(mode, compiler, nm, ar, readobj, arch, darwin, zero_fill):
	try:
		objects_dir = OUT / mode
		objects_dir.mkdir(exist_ok=True)
		args = [compiler, "emit", "--obj", FIXTURES / "math.nia", "--resource-root", SOURCE / "lib",
			"--target", TARGET, "--cache-dir", OUT / "nia-cache", "--out-dir", objects_dir]
		if mode == "host":
			args.extend(["--builtin-runtime", "host"])
		command(mode + "-emit", args)
		record(mode + "-emit", True, "same cache directory; mode " + mode)
		objects = sorted(objects_dir.rglob("*.o"))
		if not objects:
			raise RuntimeError("No emitted .o files")
		inspect(mode + "-objects", objects, arch, readobj)
		defined = symbols(command(mode + "-defined", [nm, "--defined-only", "-P", *objects]), darwin)
		undefined = symbols(command(mode + "-undefined", [nm, "--undefined-only", "-P", *objects]), darwin)
		memory = {"memcpy", "memmove", "memset"}
		required = memory | ({zero_fill} if zero_fill else set())
		if mode == "host":
			valid = not (defined & required) and memory <= undefined
		else:
			valid = required <= defined
		detail = "defined={}, undefined={}".format(sorted(defined & required), sorted(undefined & required))
		record(mode + "-memory-symbols", valid, detail)
		# Symbol failures must not prevent actual link/runtime evidence.
		archive = objects_dir / "libmath.a"
		archive_ok = False
		try:
			command(mode + "-archive", [ar, "rcs", archive, *objects])
			record(mode + "-archive", True, "all emitted objects archived")
			archive_ok = True
		except Exception as error:
			record(mode + "-archive", False, error)
		for kind, inputs in (("static", [archive]), ("direct", objects)):
			if kind == "static" and not archive_ok:
				continue
			try:
				executable = objects_dir / ("main-" + kind)
				command(mode + "-" + kind + "-link", ["cc", FIXTURES / "main.c", *inputs, "-o", executable])
				record(mode + "-" + kind + "-link", True, "normal system cc link, no duplicate-symbol override")
				inspect(mode + "-" + kind + "-exe", [executable], arch, readobj)
				text = command(mode + "-" + kind + "-run", [executable], timeout=30, cwd=objects_dir)
				if "UNIX_NIA_OK" not in text:
					raise RuntimeError("Missing UNIX_NIA_OK marker")
				record(mode + "-" + kind + "-run", True, text.strip())
			except Exception as error:
				record(mode + "-" + kind, False, error)
	except Exception as error:
		record(mode, False, error)


def main():
	if EDITION not in ("baseline", "fixed"):
		raise RuntimeError("EDITION must be baseline or fixed")
	darwin = "apple-macos" in TARGET
	linux = TARGET.endswith("-unknown-linux")
	arch = TARGET.split("-", 1)[0]
	if arch not in ("aarch64", "x86_64") or not (darwin or linux):
		raise RuntimeError("Unsupported target " + TARGET)
	expected_os = "Darwin" if darwin else "Linux"
	actual_machine = platform.machine().lower()
	aliases = {"aarch64": {"aarch64", "arm64"}, "x86_64": {"x86_64", "amd64"}}
	if platform.system() != expected_os or actual_machine not in aliases[arch]:
		raise RuntimeError("Native runner mismatch: {} {} for {}".format(platform.system(), actual_machine, TARGET))
	# An x64 process on Apple Silicon may be translated; reject that case explicitly.
	if darwin and arch == "x86_64":
		translated = command("rosetta-check", ["sysctl", "-in", "sysctl.proc_translated"])
		if translated.strip() == "1":
			raise RuntimeError("Rosetta translation is not a native x64 runner")
	command("uname", ["uname", "-a"])
	sha = command("source-sha", ["git", "rev-parse", "HEAD"]).strip()
	if sha != EXPECTED:
		raise RuntimeError("Source SHA {} != {}".format(sha, EXPECTED))
	record("source-and-native-host", True, "{} / {} / {}".format(sha, expected_os, actual_machine))
	compiler = SOURCE / "target" / "debug" / "nia"
	if not compiler.is_file() or not (SOURCE / "lib").is_dir():
		raise RuntimeError("SOURCE_ROOT must contain lib and target/debug/nia")
	nm, ar, readobj = tool("llvm-nm"), tool("llvm-ar"), tool("llvm-readobj")
	command("compiler-version", [compiler, "--version"])
	command("cc-version", ["cc", "--version"])
	zero_fill = ("bzero" if arch == "aarch64" else "__bzero") if darwin else None
	modes = ["default"] if EDITION == "baseline" else ["default", "host", "default-again"]
	for mode in modes:
		run_mode(mode, compiler, nm, ar, readobj, arch, darwin, zero_fill)


try:
	main()
except Exception as error:
	record("setup", False, error)
	(OUT / "exception.log").write_text(traceback.format_exc(), encoding="utf-8")
finally:
	success = bool(RESULTS) and all(result["passed"] for result in RESULTS)
	payload = {"source_root": str(SOURCE), "target": TARGET, "edition": EDITION, "expected_sha": EXPECTED,
		"host_system": platform.system(), "host_machine": platform.machine(), "passed": success,
		"results": RESULTS, "commands": COMMANDS}
	(OUT / "results.json").write_text(json.dumps(payload, indent=2), encoding="utf-8")
	lines = ["## Unix static library: {} / {}".format(EDITION, TARGET), "", "Source: `{}`".format(EXPECTED), "",
		"| Check | Result | Detail |", "| --- | --- | --- |"]
	for result in RESULTS:
		detail = result["detail"].replace("|", "\\|").replace("\n", " ")
		lines.append("| {} | {} | {} |".format(result["name"], "passed" if result["passed"] else "failed", detail))
	summary = "\n".join(lines) + "\n"
	(OUT / "summary.md").write_text(summary, encoding="utf-8")
	if os.environ.get("GITHUB_STEP_SUMMARY"):
		with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as stream:
			stream.write(summary)
	sys.exit(0 if success else 1)
