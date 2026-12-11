// SPDX-License-Identifier: GPL-3.0-or-later
//! Configure dependency-owned native exports and splice their prerequisites into the app plan.

use super::*;
use nia_package_metadata::{PackageDependencyReport, PackageGraphReport, PackageGraphNode, PackageId};
use nia_target::TargetConfig;
use std::cell::RefCell;

type ExportResult<T> = Result<T, BuildError>;

struct Consumer {
	action: ActionKey,
	target: TargetConfig,
	dependencies: BTreeSet<String>,
}

pub(super) fn enrich(invocation: &BuildInvocation, mut draft: BuildDraft) -> ExportResult<BuildDraft> {
	// Resolver nodes are path-qualified: a diamond can contain the same physical
	// package under several graph roots. Configure its native exports only once.
	let original: &BuildInvocation = invocation;
	let mut canonical: BuildInvocation = invocation.clone();
	canonical.package_graph_report = canonical_report(invocation)?;
	let invocation: &BuildInvocation = &canonical;
	let mut plan: BuildPlanDraft = thaw(&draft.plan);
	let mut consumers: Vec<Consumer> = Vec::new();
	for action in &plan.actions {
		let ActionKind::CompilerEmit { artifact, target, .. } = &action.kind else { continue };
		let Some(product) = plan.artifacts.iter().find(|product| product.key == *artifact) else { continue };
		if product.kind != PlanArtifactKind::Executable { continue; }
		let Some(owner) = graph_owner(original, &plan, artifact.package())? else { continue };
		let owner_source: PathBuf = graph_source(original, &owner)?;
		let owner: String = graph_root_for_source(invocation, &owner_source)?;
		let dependencies: BTreeSet<String> = application_dependencies(&invocation.package_graph_report, &owner, product.mode);
		consumers.push(Consumer { action: action.key.clone(), target: *target, dependencies });
	}
	let roots: BTreeSet<String> = consumers.iter().flat_map(|consumer| consumer.dependencies.iter().cloned()).collect();
	let targets: BTreeSet<TargetConfig> = consumers.iter().map(|consumer| consumer.target).collect();
	let mut configured_exports: BTreeMap<(String, TargetConfig), Vec<StepKey>> = BTreeMap::new();
	for (dependency_index, root) in roots.iter().enumerate() {
		let source: PathBuf = graph_source(invocation, root)?;
		if !source.join("build.nia").is_file() { continue; }
		for (target_index, target) in targets.iter().enumerate() {
			if !consumers.iter().any(|consumer| consumer.target == *target && consumer.dependencies.contains(root)) { continue; }
			let namespace: String = format!("d{dependency_index}-t{target_index}");
			let dependency: BuildInvocation = dependency_invocation(invocation, root, &source, *target, &namespace)?;
			prepare_build_directories(&dependency)?;
			let (runner, cache_key, _): (PathBuf, String, RunnerCacheStatus) = compile_build_runner(&dependency, None)?;
			// Never look up the configure cache: dependency scripts configure on every invocation.
			// Empty inputs poison publication by run_build_runner as well.
			let configured: ExportResult<BuildDraft> = run_build_runner(&dependency, &runner, &cache_key, &[], None, None);
			let cleanup: io::Result<()> = fs::remove_file(&runner);
			let configured: BuildDraft = configured?;
			if let Err(error) = cleanup {
				if error.kind() != io::ErrorKind::NotFound {
					return Err(BuildError::CleanupRunnerExecutable { path: runner, error });
				}
			}
			let exports: Vec<StepKey> = merge_exports(invocation, &dependency, &namespace, *target, thaw(&configured.plan), &mut plan)?;
			configured_exports.insert((root.clone(), *target), exports);
		}
	}
	// Connect only export frontiers. Flattening every transitive archive onto the
	// consumer would let canonical key sorting put a library before its dependent.
	for ((owner, target), exports) in &configured_exports {
		let dependencies: BTreeSet<String> = application_dependencies(&invocation.package_graph_report, owner, CompilationMode::Normal);
		let frontier: Vec<StepKey> = export_frontier(&invocation.package_graph_report, &configured_exports, &dependencies, *target);
		for step in &mut plan.steps {
			if exports.contains(&step.key) { step.dependencies.extend(frontier.iter().cloned()); }
		}
	}
	for consumer in &consumers {
		let frontier: Vec<StepKey> = export_frontier(&invocation.package_graph_report, &configured_exports, &consumer.dependencies, consumer.target);
		for step in &mut plan.steps {
			if step.action == consumer.action { step.dependencies.extend(frontier.iter().cloned()); }
		}
	}
	draft.plan = BuildPlan::freeze(plan).map_err(|error| failure(invocation, error.to_string()))?;
	Ok(draft)
}

fn canonical_report(invocation: &BuildInvocation) -> ExportResult<PackageGraphReport> {
	let mut aliases: BTreeMap<String, String> = BTreeMap::new();
	let mut identities: Vec<(PathBuf, PackageId, String)> = Vec::new();
	for node in &invocation.package_graph_report.resolved {
		let source: PathBuf = graph_source(invocation, &node.root)?;
		let existing: Option<&(PathBuf, PackageId, String)> = identities.iter()
			.find(|(physical, package, _)| *physical == source && *package == node.manifest.package);
		let canonical: String = if let Some((_, _, root)) = existing {
			root.clone()
		} else {
			identities.push((source, node.manifest.package.clone(), node.root.clone()));
			node.root.clone()
		};
		aliases.insert(node.root.clone(), canonical);
	}
	let mut report: PackageGraphReport = invocation.package_graph_report.clone();
	report.resolved.retain(|node| aliases.get(&node.root) == Some(&node.root));
	for edge in &mut report.declared {
		if let Some(owner) = aliases.get(&edge.owner_root) { edge.owner_root = owner.clone(); }
		if let Some(root) = &mut edge.resolved_root {
			if let Some(canonical) = aliases.get(root) { *root = canonical.clone(); }
		}
	}
	// Merged aliases can repeat the same declaration. Keep one deterministic
	// edge while retaining distinct sources, versions, scopes, and aliases.
	let mut declared: Vec<PackageDependencyReport> = Vec::new();
	for edge in report.declared {
		if !declared.contains(&edge) { declared.push(edge); }
	}
	report.declared = declared;
	Ok(report)
}

fn export_frontier(report: &PackageGraphReport, configured: &BTreeMap<(String, TargetConfig), Vec<StepKey>>, dependencies: &BTreeSet<String>, target: TargetConfig) -> Vec<StepKey> {
	let available: Vec<String> = dependencies.iter().filter(|root| configured.get(&((*root).clone(), target)).is_some_and(|exports| !exports.is_empty())).cloned().collect();
	let mut result: Vec<StepKey> = Vec::new();
	for root in &available {
		let covered: bool = available.iter().any(|other| other != root && application_dependencies(report, other, CompilationMode::Normal).contains(root));
		if !covered {
			if let Some(exports) = configured.get(&((*root).clone(), target)) { result.extend(exports.iter().cloned()); }
		}
	}
	result
}

fn thaw(plan: &BuildPlan) -> BuildPlanDraft {
	BuildPlanDraft {
		root_package: plan.root_package().clone(),
		packages: plan.packages().to_vec(),
		host_target: *plan.host_target(),
		artifact_target: *plan.artifact_target(),
		modules: plan.modules().to_vec(),
		artifacts: plan.artifacts().to_vec(),
		actions: plan.actions().to_vec(),
		steps: plan.steps().to_vec(),
		default_step: plan.default_step().cloned(),
		selected_step: plan.selected_step().cloned(),
	}
}

fn failure(invocation: &BuildInvocation, message: impl Into<String>) -> BuildError {
	BuildError::PreparePlanDraft {
		path: invocation.plan_draft.clone(),
		error: io::Error::new(io::ErrorKind::InvalidData, message.into()),
	}
}

fn graph_source(invocation: &BuildInvocation, root: &str) -> ExportResult<PathBuf> {
	if root.is_empty() { return Ok(invocation.package_root.clone()); }
	invocation.package_graph_report.declared.iter()
		.find(|edge| edge.resolved_root.as_deref() == Some(root) && edge.source_root.is_some())
		.and_then(|edge| edge.source_root.clone()).map(normalize_host_path)
		.ok_or_else(|| failure(invocation, format!("resolved dependency `{root}` has no source root")))
}

fn graph_owner(invocation: &BuildInvocation, plan: &BuildPlanDraft, key: &PackageKey) -> ExportResult<Option<String>> {
	if *key == plan.root_package { return Ok(Some(String::new())); }
	let package: &PlanPackage = plan.packages.iter().find(|package| package.key == *key)
		.ok_or_else(|| failure(invocation, format!("undeclared dependency export package `{}`", key.as_str())))?;
	let source: PathBuf = package_source_root(invocation, package)
		.ok_or_else(|| failure(invocation, format!("cannot resolve package `{}`", key.as_str())))?;
	// Explicit local packages outside the manifest graph keep their existing
	// behavior; only actual resolved manifest packages participate here.
	if matches!(package.source, PlanPackageSource::Local(_)) {
		return Ok(graph_root_for_source(invocation, &source).ok());
	}
	graph_root_for_source(invocation, &source).map(Some)
}

fn graph_root_for_source(invocation: &BuildInvocation, source: &Path) -> ExportResult<String> {
	let source: PathBuf = normalize_host_path(source.to_path_buf());
	if source == invocation.package_root { return Ok(String::new()); }
	invocation.package_graph_report.declared.iter()
		.find(|edge| edge.source_root.as_ref().is_some_and(|path| normalize_host_path(path.clone()) == source) && edge.resolved_root.is_some())
		.and_then(|edge| edge.resolved_root.clone())
		.ok_or_else(|| failure(invocation, format!("native export package source `{}` is outside the resolved manifest graph", source.display())))
}

fn application_dependencies(report: &PackageGraphReport, owner: &str, mode: CompilationMode) -> BTreeSet<String> {
	let mut visited: BTreeSet<String> = BTreeSet::from([owner.to_string()]);
	let mut pending: Vec<String> = vec![owner.to_string()];
	let mut result: BTreeSet<String> = BTreeSet::new();
	while let Some(current) = pending.pop() {
		for edge in report.declared.iter().filter(|edge| edge.owner_root == current) {
			let visible: bool = match edge.dependency.scope {
				DependencyScope::Build => false,
				DependencyScope::Development => current == owner && mode == CompilationMode::Test,
				DependencyScope::Runtime | DependencyScope::Optional | DependencyScope::Lazy => true,
			};
			if !visible { continue; }
			let Some(root) = &edge.resolved_root else { continue };
			if edge.source_root.is_none() { continue; }
			if visited.insert(root.clone()) { result.insert(root.clone()); pending.push(root.clone()); }
		}
	}
	result
}

fn dependency_invocation(root: &BuildInvocation, graph_root: &str, source: &Path, target: TargetConfig, namespace: &str) -> ExportResult<BuildInvocation> {
	let node: &PackageGraphNode = root.package_graph_report.resolved.iter().find(|node| node.root == graph_root)
		.ok_or_else(|| failure(root, format!("missing resolved package `{graph_root}`")))?;
	let mut selected: BTreeSet<String> = BTreeSet::from([graph_root.to_string()]);
	let mut pending: Vec<String> = vec![graph_root.to_string()];
	while let Some(owner) = pending.pop() {
		for edge in root.package_graph_report.declared.iter().filter(|edge| edge.owner_root == owner) {
			if let Some(resolved) = &edge.resolved_root {
				if selected.insert(resolved.clone()) { pending.push(resolved.clone()); }
			}
		}
	}
	let mut report: PackageGraphReport = root.package_graph_report.clone();
	report.resolved.retain(|node| selected.contains(&node.root));
	report.declared.retain(|edge| selected.contains(&edge.owner_root));
	for node in &mut report.resolved { if node.root == graph_root { node.root.clear(); } }
	for edge in &mut report.declared {
		if edge.owner_root == graph_root { edge.owner_root.clear(); }
		if edge.resolved_root.as_deref() == Some(graph_root) { edge.resolved_root = Some(String::new()); }
	}
	let mut invocation: BuildInvocation = root.clone();
	invocation.toolchain = Arc::new(root.toolchain.with_artifact_target(target));
	invocation.package_root = source.to_path_buf();
	invocation.package_source_fingerprint = node.source_fingerprint;
	invocation.package_graph_report = report;
	invocation.build_script = source.join("build.nia");
	invocation.manifest_package = Some(node.manifest.package.clone());
	invocation.manifest_artifacts.clear();
	invocation.manifest_library = None;
	invocation.profile_cpu = root.profile_cpu;
	invocation.step = BuildStepSelection::List;
	invocation.run_arguments.clear();
	let state: PathBuf = root.tmp_dir.join("dependency-config").join(namespace);
	invocation.build_dir = state.join("out");
	invocation.cache_dir = state.join("cache");
	invocation.artifact_cache_dir = root.artifact_cache_dir.clone();
	invocation.tmp_dir = state.join("tmp");
	let transient: String = next_build_invocation_name();
	invocation.runner_executable = invocation.tmp_dir.join(format!("runner-{transient}"));
	invocation.runner_config = invocation.tmp_dir.join(format!("runner-{transient}.config"));
	invocation.plan_draft = invocation.tmp_dir.join(format!("plan-{transient}.draft"));
	invocation.plan_path = invocation.build_dir.join("build-plan.bin");
	Ok(invocation)
}

struct Remap<'a> {
	invocation: &'a BuildInvocation,
	namespace: &'a str,
	packages: BTreeMap<PackageKey, PackageKey>,
	used_packages: RefCell<BTreeSet<PackageKey>>,
}

impl Remap<'_> {
	fn package(&self, key: &PackageKey) -> ExportResult<PackageKey> {
		self.used_packages.borrow_mut().insert(key.clone());
		self.packages.get(key).cloned().ok_or_else(|| failure(self.invocation, format!("undeclared export package `{}`", key.as_str())))
	}
	fn module(&self, key: &ModuleKey) -> ExportResult<ModuleKey> {
		ModuleKey::new(self.package(key.package())?, key.name()).map_err(|error| failure(self.invocation, error.to_string()))
	}
	fn artifact(&self, key: &ArtifactKey) -> ExportResult<ArtifactKey> {
		ArtifactKey::new(self.package(key.package())?, key.name()).map_err(|error| failure(self.invocation, error.to_string()))
	}
	fn action(&self, key: &ActionKey) -> ExportResult<ActionKey> {
		ActionKey::new(self.package(key.package())?, key.name()).map_err(|error| failure(self.invocation, error.to_string()))
	}
	fn step(&self, key: &StepKey) -> ExportResult<StepKey> {
		StepKey::new(self.package(key.package())?, key.name()).map_err(|error| failure(self.invocation, error.to_string()))
	}
	fn path(&self, path: &LogicalPath) -> ExportResult<LogicalPath> {
		let root: LogicalPathRoot = match path.root() {
			LogicalPathRoot::Package(package) => LogicalPathRoot::Package(self.package(package)?),
			LogicalPathRoot::Artifact(artifact) => LogicalPathRoot::Artifact(self.artifact(artifact)?),
			other => other.clone(),
		};
		let mut value: String = path.protocol_path();
		if matches!(root, LogicalPathRoot::Build | LogicalPathRoot::Cache) {
			value = if value.is_empty() { format!("native/{}", self.namespace) } else { format!("native/{}/{value}", self.namespace) };
		}
		LogicalPath::new(root, &value).map_err(|error| failure(self.invocation, error.to_string()))
	}
	fn paths(&self, paths: &mut [LogicalPath]) -> ExportResult<()> {
		for path in paths { *path = self.path(path)?; }
		Ok(())
	}
	fn command(&self, command: &mut CommandAction) -> ExportResult<()> {
		if let CommandProgram::Path(path) = &mut command.program { *path = self.path(path)?; }
		for argument in &mut command.arguments {
			match argument {
				CommandArgument::Literal(_) => {},
				CommandArgument::InputPath(path) | CommandArgument::OutputPath(path) | CommandArgument::OutputDirectory(path) => *path = self.path(path)?,
			}
		}
		if let CommandStdin::InputPath(path) = &mut command.stdin { *path = self.path(path)?; }
		command.working_directory = self.path(&command.working_directory)?;
		self.paths(&mut command.inputs)?;
		self.paths(&mut command.outputs)
	}
	fn kind(&self, kind: &mut ActionKind) -> ExportResult<()> {
		match kind {
			ActionKind::CompilerCheck { module, .. } => *module = self.module(module)?,
			ActionKind::CompilerEmit { artifact, static_archives, .. } => {
				*artifact = self.artifact(artifact)?;
				for archive in static_archives { *archive = self.artifact(archive)?; }
			},
			ActionKind::ExternalCommand(command) | ActionKind::RunExecutable(command) | ActionKind::TestExecutable(command) => self.command(command)?,
			ActionKind::GeneratedFile { output, .. } => *output = self.path(output)?,
			ActionKind::InstallArtifact { artifact, destination } => {
				*artifact = self.artifact(artifact)?;
				*destination = self.path(destination)?;
			},
			ActionKind::NativeArchive(archive) => archive.path = self.path(&archive.path)?,
			ActionKind::Aggregate | ActionKind::Uncacheable { .. } => {},
		}
		Ok(())
	}
}

fn merge_exports(root: &BuildInvocation, dependency: &BuildInvocation, namespace: &str, target: TargetConfig, mut source: BuildPlanDraft, destination: &mut BuildPlanDraft) -> ExportResult<Vec<StepKey>> {
	let export_actions: BTreeSet<ActionKey> = source.actions.iter().filter_map(|action| {
		match &action.kind { ActionKind::NativeArchive(archive) if archive.target == target => Some(action.key.clone()), _ => None }
	}).collect();
	let exports: Vec<StepKey> = source.steps.iter().filter(|step| export_actions.contains(&step.action)).map(|step| step.key.clone()).collect();
	if exports.is_empty() { return Ok(Vec::new()); }
	let mut retained: BTreeSet<StepKey> = BTreeSet::new();
	let mut pending: Vec<StepKey> = exports.clone();
	while let Some(key) = pending.pop() {
		if !retained.insert(key.clone()) { continue; }
		let step: &PlanStep = source.steps.iter().find(|step| step.key == key)
			.ok_or_else(|| failure(root, format!("missing native export prerequisite `{}`", key.name())))?;
		pending.extend(step.dependencies.iter().cloned());
	}
	source.steps.retain(|step| retained.contains(&step.key));
	let actions: BTreeSet<ActionKey> = source.steps.iter().map(|step| step.action.clone()).collect();
	source.actions.retain(|action| actions.contains(&action.key));
	// Do not import unrelated artifacts: freeze requires a producer for every declaration.
	let artifacts: BTreeSet<ArtifactKey> = source.actions.iter().filter_map(|action| match &action.kind {
		ActionKind::CompilerEmit { artifact, .. } => Some(artifact.clone()), _ => None,
	}).collect();
	source.artifacts.retain(|artifact| artifacts.contains(&artifact.key));
	let mut modules: BTreeSet<ModuleKey> = source.artifacts.iter().map(|artifact| artifact.root_module.clone()).collect();
	for action in &source.actions { if let ActionKind::CompilerCheck { module, .. } = &action.kind { modules.insert(module.clone()); } }
	source.modules.retain(|module| modules.contains(&module.key));
	let mut packages: BTreeMap<PackageKey, PackageKey> = BTreeMap::new();
	for (index, package) in source.packages.iter().enumerate() {
		let key: PackageKey = PackageKey::new(format!("{namespace}-p{index}")).map_err(|error| failure(root, error.to_string()))?;
		packages.insert(package.key.clone(), key);
	}
	let remap: Remap<'_> = Remap { invocation: root, namespace, packages, used_packages: RefCell::new(BTreeSet::new()) };
	for mut module in source.modules {
		module.key = remap.module(&module.key)?;
		module.root_source = remap.path(&module.root_source)?;
		for import in &mut module.imports { import.path = remap.path(&import.path)?; }
		destination.modules.push(module);
	}
	for mut artifact in source.artifacts {
		artifact.key = remap.artifact(&artifact.key)?;
		artifact.root_module = remap.module(&artifact.root_module)?;
		artifact.output = remap.path(&artifact.output)?;
		destination.artifacts.push(artifact);
	}
	for mut action in source.actions {
		action.key = remap.action(&action.key)?;
		remap.kind(&mut action.kind)?;
		destination.actions.push(action);
	}
	for mut step in source.steps {
		step.key = remap.step(&step.key)?;
		step.action = remap.action(&step.action)?;
		step.visibility = StepVisibility::Internal;
		for prerequisite in &mut step.dependencies { *prerequisite = remap.step(prerequisite)?; }
		destination.steps.push(step);
	}
	let exports: Vec<StepKey> = exports.iter().map(|step| remap.step(step)).collect::<ExportResult<Vec<StepKey>>>()?;
	for package in &source.packages {
		if !remap.used_packages.borrow().contains(&package.key) { continue; }
		let physical: PathBuf = package_source_root(dependency, package)
			.ok_or_else(|| failure(root, format!("cannot resolve dependency export package `{}`", package.key.as_str())))?;
		let graph_root: String = graph_root_for_source(root, &physical)?;
		destination.packages.push(PlanPackage { key: remap.package(&package.key)?, source: PlanPackageSource::ResolvedDependency(graph_root) });
	}
	Ok(exports)
}
