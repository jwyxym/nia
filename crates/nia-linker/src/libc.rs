// SPDX-License-Identifier: GPL-3.0-or-later
//! Target GCC supplies the CRT/SDK contract; the selected linker still links.
use std::{env, path::PathBuf, process::{Command, Output}};
use nia_target::{Arch, Os, TargetConfig};
use crate::{ExecutableForm, LinkOptions, LinkerConfigError, find_program_on_path};

pub(super) struct LibcInputs {
	pub head: Vec<String>,
	pub tail: Vec<String>,
	pub paths: Vec<String>,
	pub sysroot: Option<String>,
}

fn failure(message: String) -> LinkerConfigError {
	LinkerConfigError::Libc { message }
}

fn probe(program: &str, sysroot: Option<&str>, argument: &str) -> Result<String, LinkerConfigError> {
	let mut command: Command = Command::new(program);
	if let Some(root) = sysroot {
		command.arg(format!("--sysroot={root}"));
	}
	let output: Output = command.arg(argument).output().map_err(|error| failure(format!("cannot probe target GCC `{program}`: {error}")))?;
	if !output.status.success() {
		return Err(failure(format!("target GCC `{program}` probe `{argument}` failed: {}", String::from_utf8_lossy(&output.stderr))));
	}
	String::from_utf8(output.stdout).map(|text: String| text.trim().to_string()).map_err(|_| failure(format!("target GCC `{program}` returned non-UTF-8 probe output")))
}

fn file(program: &str, sysroot: Option<&str>, name: &str) -> Result<String, LinkerConfigError> {
	let value: String = probe(program, sysroot, &format!("-print-file-name={name}"))?;
	let path: PathBuf = PathBuf::from(&value);
	if value == name || !path.is_absolute() || !path.is_file() {
		return Err(failure(format!("target GCC `{program}` cannot locate `{name}`; install the target libc/GCC SDK or select NIA_TARGET_CC and --sysroot")));
	}
	Ok(value)
}

pub(super) fn resolve(options: &LinkOptions, target: TargetConfig, form: &ExecutableForm) -> Result<LibcInputs, LinkerConfigError> {
	if !matches!((target.os(), target.arch()), (Os::Linux, Arch::X86_64 | Arch::Aarch64)) {
		return Err(failure(format!("libc startup is unavailable for `{target}`")));
	}
	let triple: String = format!("{}-linux-gnu", target.arch().name());
	let program: String = if let Ok(explicit) = env::var("NIA_TARGET_CC") {
		find_program_on_path(&explicit).ok_or_else(|| failure(format!("target GCC `{explicit}` was not found")))?
	} else if let Some(cross) = find_program_on_path(&format!("{triple}-gcc")) {
		cross
	} else if TargetConfig::host() == Some(target) {
		find_program_on_path("gcc").ok_or_else(|| failure(format!("no target GCC for `{target}`; set NIA_TARGET_CC")))?
	} else {
		return Err(failure(format!("no target GCC for `{target}`; install {triple}-gcc or set NIA_TARGET_CC (host GCC is not a cross SDK)")));
	};
	let machine: String = probe(&program, None, "-dumpmachine")?;
	let parts: Vec<&str> = machine.split('-').collect();
	if parts.first().copied() != Some(target.arch().name()) || !parts.contains(&"linux") || !parts.contains(&"gnu") {
		return Err(failure(format!("target GCC `{program}` targets `{machine}`, expected `{triple}`")));
	}
	let discovered: String = probe(&program, options.sysroot.as_deref(), "-print-sysroot")?;
	let sysroot: Option<String> = options.sysroot.clone().or_else(|| (!discovered.is_empty()).then_some(discovered));
	if let Some(root) = &sysroot {
		let path: PathBuf = PathBuf::from(root);
		if !path.is_absolute() || !path.is_dir() {
			return Err(failure(format!("target sysroot `{root}` must be an existing absolute directory")));
		}
	}
	let (entry, begin, end): (&str, &str, &str) = match form {
		ExecutableForm::StaticPie => ("rcrt1.o", "crtbeginS.o", "crtendS.o"),
		ExecutableForm::Static => ("crt1.o", "crtbeginT.o", "crtend.o"),
		ExecutableForm::Dynamic(_) => ("Scrt1.o", "crtbeginS.o", "crtendS.o"),
	};
	let mut head: Vec<String> = Vec::new();
	for name in [entry, "crti.o", begin] {
		head.push(file(&program, sysroot.as_deref(), name)?);
	}
	let mut tail: Vec<String> = vec!["--start-group".to_string()];
	// Exact archive paths prevent a host linker from silently substituting its GCC runtime.
	tail.push(file(&program, sysroot.as_deref(), "libgcc.a")?);
	tail.push(file(&program, sysroot.as_deref(), "libgcc_eh.a")?);
	tail.push(if matches!(form, ExecutableForm::Dynamic(_)) { "-lc".to_string() } else { file(&program, sysroot.as_deref(), "libc.a")? });
	tail.push("--end-group".to_string());
	for name in [end, "crtn.o"] {
		tail.push(file(&program, sysroot.as_deref(), name)?);
	}
	let search: String = probe(&program, sysroot.as_deref(), "-print-search-dirs")?;
	let libraries: &str = search.lines().find_map(|line: &str| line.strip_prefix("libraries: =")).ok_or_else(|| failure(format!("target GCC `{program}` omitted library search paths")))?;
	let mut paths: Vec<String> = Vec::new();
	for path in env::split_paths(libraries) {
		if path.is_absolute() && path.is_dir() {
			paths.push(path.to_string_lossy().into_owned());
		}
	}
	Ok(LibcInputs { head, tail, paths, sysroot })
}
