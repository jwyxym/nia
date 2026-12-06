param(
	[Parameter(Mandatory)][ValidateSet('aarch64-pc-windows-msvc', 'x86_64-pc-windows-msvc')][string]$Target,
	[string]$Nia,
	[switch]$Prepared
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = $PSScriptRoot
$out = Join-Path $root "out/$Target"
New-Item -ItemType Directory -Force $out | Out-Null
$results = [System.Collections.Generic.List[object]]::new()
$expectedMachine = if ($Target.StartsWith('aarch64')) { 0xAA64 } else { 0x8664 }

function Add-Result([string]$Name, [string]$Status, [string]$Detail) {
	$results.Add([pscustomobject]@{ name = $Name; status = $Status; detail = $Detail })
	Write-Host "[$Status] ${Name}: $Detail"
}

function Invoke-Recorded([string]$Name, [string]$Program, [string[]]$Arguments) {
	$log = Join-Path $out "$Name.log"
	"$Program $($Arguments -join ' ')" | Set-Content $log
	try {
		& $Program @Arguments 2>&1 | Tee-Object -FilePath $log -Append | Out-Host
		$code = $LASTEXITCODE
		"Exit code: $code" | Add-Content $log
		if ($code -ne 0) {
			Add-Result $Name 'failed' "Exit code $code; see $Name.log"
			return $false
		}
		Add-Result $Name 'passed' "Exit code 0; see $Name.log"
		return $true
	} catch {
		$_ | Out-String | Add-Content $log
		Add-Result $Name 'failed' $_.Exception.Message
		return $false
	}
}

function Test-Pe([string]$Name, [string]$Path) {
	try {
		$bytes = [System.IO.File]::ReadAllBytes($Path)
		if ($bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) { throw 'Missing MZ signature' }
		$offset = [BitConverter]::ToInt32($bytes, 0x3C)
		if ([BitConverter]::ToUInt32($bytes, $offset) -ne 0x4550) { throw 'Missing PE signature' }
		$machine = [BitConverter]::ToUInt16($bytes, $offset + 4)
		$description = 'PE Machine = 0x{0:X4}; expected 0x{1:X4}' -f $machine, $expectedMachine
		if ($machine -ne $expectedMachine) { throw $description }
		Add-Result $Name 'passed' $description
		return $true
	} catch {
		Add-Result $Name 'failed' $_.Exception.Message
		return $false
	}
}

function Invoke-Binary([string]$Name, [string]$Path, [string]$Marker) {
	try {
		$stdout = Join-Path $out "$Name.stdout.log"
		$stderr = Join-Path $out "$Name.stderr.log"
		$process = Start-Process -FilePath $Path -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
		if (-not $process.WaitForExit(30000)) {
			$process.Kill()
			$process.WaitForExit()
			throw 'Execution timed out after 30 seconds'
		}
		$process.WaitForExit()
		$text = (Get-Content $stdout -Raw -ErrorAction SilentlyContinue) + (Get-Content $stderr -Raw -ErrorAction SilentlyContinue)
		Write-Host $text
		if ($process.ExitCode -ne 0) { throw "Exit code $($process.ExitCode)" }
		if ($text -notmatch [regex]::Escape($Marker)) { throw "Missing success marker: $Marker" }
		Add-Result $Name 'passed' "Exit code 0 and marker $Marker"
	} catch {
		Add-Result $Name 'failed' $_.Exception.Message
	}
}

try {
	$environment = [ordered]@{
		target = $Target
		runner_arch = $env:RUNNER_ARCH
		os_arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
		process_arch = [System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString()
		compiler = $Nia
		release = 'source-built 0.4.0-dev'
		prepared = [bool]$Prepared
		commit = $env:GITHUB_SHA
	}
	$environment | ConvertTo-Json | Set-Content (Join-Path $out 'environment.json')
	if ($environment.os_arch -ne 'Arm64') { throw 'This experiment requires a native ARM64 Windows OS' }
	$objectsDir = Join-Path $out 'objects'
	$pureExe = Join-Path $out 'pure-nia.exe'
	if ($Prepared) {
		$manifest = Get-Content (Join-Path $out 'compile-results.json') -Raw | ConvertFrom-Json
		if ($manifest.commit -ne $env:GITHUB_SHA -or $manifest.target -ne $Target) {
			throw 'Prepared artifacts do not match this commit and target'
		}
		$objectsOk = $manifest.objects_exit -eq 0
		$pureOk = $manifest.executable_exit -eq 0
		$hostObjectsOk = $manifest.host_objects_exit -eq 0
		Add-Result 'nia-host-objects' $(if ($hostObjectsOk) { 'passed' } else { 'failed' }) "Host memory mode compiler exit code $($manifest.host_objects_exit)"
		Add-Result 'nia-objects' $(if ($objectsOk) { 'passed' } else { 'failed' }) "Source-built compiler exit code $($manifest.objects_exit); see nia-objects.log"
		Add-Result 'nia-executable' $(if ($pureOk) { 'passed' } else { 'failed' }) "Source-built compiler exit code $($manifest.executable_exit); see nia-executable.log"
	} else {
		$null = Invoke-Recorded 'compiler-version' $Nia @('--version')
		$null = Invoke-Recorded 'compiler-help' $Nia @('help', 'emit', '--obj')
		$objectsOk = Invoke-Recorded 'nia-objects' $Nia @('emit', '--obj', (Join-Path $root 'math.nia'), '--target', $Target, '--out-dir', $objectsDir)
		$hostObjectsOk = Invoke-Recorded 'nia-host-objects' $Nia @('emit', '--obj', (Join-Path $root 'math.nia'), '--builtin-runtime', 'host', '--target', $Target, '--out-dir', (Join-Path $out 'host-objects'))
		$pureOk = Invoke-Recorded 'nia-executable' $Nia @('emit', '--exe', (Join-Path $root 'main.nia'), '--target', $Target, '-o', $pureExe)
	}
	if ($pureOk -and (Test-Path $pureExe)) {
		if (Test-Pe 'pure-nia-architecture' $pureExe) { Invoke-Binary 'pure-nia-run' $pureExe 'PURE_NIA_OK' }
		else { Add-Result 'pure-nia-run' 'blocked' 'Wrong or invalid PE architecture' }
	} else {
		Add-Result 'pure-nia-run' 'blocked' 'Nia did not produce an executable'
	}

	if ($objectsOk) {
		try {
			# Use the installed VS tools; no Rust/Node package manager or compiler source build.
			$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
			$installation = & $vswhere -latest -products '*' -property installationPath
			if (-not $installation) { throw 'Visual Studio installation not found' }
			$architecture = if ($Target.StartsWith('aarch64')) { 'arm64' } else { 'x64' }
			$devcmd = Join-Path $installation 'Common7/Tools/VsDevCmd.bat'
			$command = "`"$devcmd`" -no_logo -arch=$architecture -host_arch=x64 >nul && set"
			$variables = & cmd.exe /d /s /c $command
			if ($LASTEXITCODE -ne 0) { throw 'VsDevCmd failed to initialize target tools' }
			foreach ($line in $variables) {
				if ($line -match '^([^=]+)=(.*)$') { [Environment]::SetEnvironmentVariable($matches[1], $matches[2], 'Process') }
			}
			$objects = @(Get-ChildItem $objectsDir -Recurse -File | Where-Object { $_.Extension -in '.obj', '.o' })
			if ($objects.Count -eq 0) { throw 'No object files produced' }
			$headersOk = Invoke-Recorded 'object-headers' 'dumpbin.exe' (@('/headers') + @($objects.FullName))
			$library = Join-Path $out 'nia-math.lib'
			$archiveOk = Invoke-Recorded 'static-library' 'lib.exe' (@('/nologo', "/MACHINE:$architecture", "/OUT:$library") + @($objects.FullName))
			if ($archiveOk) {
				$null = Invoke-Recorded 'library-headers' 'dumpbin.exe' @('/headers', $library)
				$hostObjects = @(Get-ChildItem (Join-Path $out 'host-objects') -Recurse -File | Where-Object { $_.Extension -in '.obj', '.o' })
				if (-not $hostObjectsOk -or $hostObjects.Count -eq 0) { throw 'Host-mode objects missing' }
				$hostLibrary = Join-Path $out 'nia-math-host.lib'
				$hostArchiveOk = Invoke-Recorded 'host-static-library' 'lib.exe' (@('/nologo', "/MACHINE:$architecture", "/OUT:$hostLibrary") + @($hostObjects.FullName))
				if (-not $hostArchiveOk) { throw 'Host-mode archive failed' }
				$mixedExe = Join-Path $out 'c-with-nia.exe'
				$linkOk = Invoke-Recorded 'c-link' 'cl.exe' @('/nologo', '/W4', (Join-Path $root 'main.c'), $hostLibrary, "/Fo$(Join-Path $out 'main.obj')", "/Fe$mixedExe", '/link', "/MACHINE:$architecture")
				if ($linkOk -and (Test-Path $mixedExe)) {
					if (Test-Pe 'c-nia-architecture' $mixedExe) { Invoke-Binary 'c-nia-run' $mixedExe 'C_NIA_OK' }
					else { Add-Result 'c-nia-run' 'blocked' 'Wrong or invalid PE architecture' }
				} else { Add-Result 'c-nia-run' 'blocked' 'C linker did not produce an executable' }
				# Independently exercise a C/Win32 entry without CRT symbol conflicts.
				$bareExe = Join-Path $out 'c-bare-with-nia.exe'
				$bareOk = Invoke-Recorded 'c-bare-link' 'cl.exe' @('/nologo', '/W4', '/GS-', '/Zl', (Join-Path $root 'main-bare.c'), $library, "/Fo$(Join-Path $out 'main-bare.obj')", "/Fe$bareExe", '/link', '/NODEFAULTLIB', '/ENTRY:mainCRTStartup', '/SUBSYSTEM:CONSOLE', 'kernel32.lib', "/MACHINE:$architecture")
				if ($bareOk -and (Test-Path $bareExe)) {
					if (Test-Pe 'c-bare-nia-architecture' $bareExe) { Invoke-Binary 'c-bare-nia-run' $bareExe 'C_NIA_BARE_OK' }
					else { Add-Result 'c-bare-nia-run' 'blocked' 'Wrong or invalid PE architecture' }
				} else { Add-Result 'c-bare-nia-run' 'blocked' 'CRT-free C linker did not produce an executable' }
			} else {
				Add-Result 'c-link' 'blocked' 'Static library creation failed'
				Add-Result 'c-nia-run' 'blocked' 'No mixed-language executable'
			}
		} catch {
			Add-Result 'native-toolchain' 'failed' $_.Exception.Message
			Add-Result 'c-nia-run' 'blocked' 'Native toolchain or object preparation failed'
		}
	} else {
		Add-Result 'static-library' 'blocked' 'Nia rejected object compilation; no objects to archive'
		Add-Result 'c-link' 'blocked' 'No Nia static library available'
		Add-Result 'c-nia-run' 'blocked' 'No mixed-language executable available'
		Add-Result 'c-bare-link' 'blocked' 'No Nia static library available'
		Add-Result 'c-bare-nia-run' 'blocked' 'No CRT-free mixed-language executable available'
	}
} catch {
	Add-Result 'experiment-setup' 'failed' $_.Exception.Message
} finally {
	$results | ConvertTo-Json -Depth 5 | Set-Content (Join-Path $out 'results.json')
	$mode = if ($Target.StartsWith('aarch64')) { 'Native ARM64 target (required experiment)' } else { 'x64 control on ARM64 OS (emulated execution, NOT ARM64 target success)' }
	$summary = @("## Source-built Nia: $Target", '', $mode, '', '| Stage | Status | Detail |', '| --- | --- | --- |')
	foreach ($result in $results) {
		$detail = $result.detail.Replace('|', '\|').Replace("`r", ' ').Replace("`n", ' ')
		$summary += "| $($result.name) | $($result.status) | $detail |"
	}
	$summary | Set-Content (Join-Path $out 'summary.md')
	if ($env:GITHUB_STEP_SUMMARY) { $summary | Add-Content $env:GITHUB_STEP_SUMMARY }
}

if (@($results | Where-Object { $_.status -ne 'passed' }).Count -gt 0) { exit 1 }
exit 0
