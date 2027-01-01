//! Scenario: defines what to tune and how.
//!
//! From the CLI, a scenario is loaded from a YAML file.  The only required
//! keys are `algo`, `paramfile`, one of `instance_file` / `instances`,
//! `cutoff_time`, and `tuner_timeout`.  Everything else has a sensible default.
//!
//! ```yaml
//! algo: path/to/solver_wrapper
//! paramfile: solver.params
//! initial_config:             # optional; must contain every parameter
//!   engine: quick
//!   threads: 4
//! # initial_config_file: initial-config.yaml  # alternative YAML mapping
//! instance_file: instances/train.txt
//! test_instance_file: instances/test.txt   # optional
//! cutoff_time: 60.0
//! tuner_timeout: 300.0
//! # --- tuner knobs (all optional, shown with defaults) ---
//! run_obj: runtime            # runtime | quality
//! overall_obj: mean           # mean | median
//! approach: focused           # focused | basic | random
//! perturbation_strength: 4
//! restart_probability: 0.0    # ParamILS p_restart; 0 = never
//! restart_failures: 0         # restart after k rejected local optima; 0 = never
//! restart_target: incumbent   # incumbent | random
//! restart_strength: 0         # steps from the incumbent; 0 = 2 * perturbation_strength
//! acceptance_tolerance: 0.0   # accept within this margin of the incumbent
//! random_probes: 0            # ParamILS R; 0 = start from the given config only
//! initial_fidelity: 1
//! fidelity_step: 1
//! bound_multiplier: 10.0
//! pruning: true
//! iterative_deepening: false
//! lambda_n: 0.5
//! lambda_c: 0.5
//! lambda_t: 0.5
//! cores: 0                    # 0 = all available
//! num_run: 0
//! instance_shuffle: true       # shuffle instances once before dispatch (see docs)
//! instance_shuffle_seed: 0     # deterministic given a fixed seed
//! futell: false               # checkpoint-based early rejection of BLS neighbours
//! futell_checkpoint: 1.0      # horizon, as a multiple of cutoff_time
//! futell_cores: ~             # virtual worker count; null = same as `cores`
//! futell_tolerance: 0.0       # relative rejection margin
//! cache_db: ":memory:"          # use a file path to persist across runs
//! debug: false
//! debug_wrapper: false
//! debug_solver: false
//! debug_log: ~                # path, or omit / null
//! ```
//!
//! From Python, a scenario is passed as a dict — no file needed.
//! `instances` (a list of paths) may be used instead of `instance_file`.

use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer};
use std::{collections::HashMap, fs};

use crate::DebugOptions;
use crate::ils::{Approach, IlsOptions, RestartTarget};
use crate::params::{Config, ParamSpace};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunObjective {
    Runtime,
    Quality,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverallObjective {
    Mean,
    Median,
}

fn default_approach() -> String {
    "focused".to_string()
}
fn default_perturbation_strength() -> usize {
    4
}
fn default_restart_target() -> String {
    "incumbent".to_string()
}
fn default_fidelity() -> usize {
    1
}
fn default_bound_multiplier() -> f64 {
    10.0
}
fn default_pruning() -> bool {
    true
}
fn default_lambda() -> f64 {
    0.5
}
fn default_cache_db() -> String {
    ":memory:".to_string()
}
fn default_penalty() -> f64 {
    1.0
}
fn default_run_obj() -> RunObjective {
    RunObjective::Runtime
}
fn default_overall_obj() -> OverallObjective {
    OverallObjective::Mean
}
fn default_true() -> bool {
    true
}
fn default_future_telling_checkpoint() -> f64 {
    1.0
}

/// Full scenario description — the single source of truth for all tuning knobs.
#[derive(Debug, Clone, Deserialize)]
pub struct Scenario {
    /// Command (or path) used to run the target algorithm.
    pub algo: String,

    /// Path to the `.params` file describing the parameter space.
    pub paramfile: String,

    /// Complete initial parameter configuration, as an inline YAML mapping.
    #[serde(default, deserialize_with = "deserialize_optional_config")]
    pub initial_config: Option<Config>,

    /// YAML file containing the complete initial parameter configuration.
    #[serde(default)]
    pub initial_config_file: Option<String>,

    /// File listing training instance paths, one per line.
    /// Mutually exclusive with `instances`; one must be set.
    #[serde(default)]
    pub instance_file: Option<String>,

    /// Inline list of training instance paths (Python / programmatic use).
    /// Mutually exclusive with `instance_file`.
    #[serde(default)]
    pub instances: Option<Vec<String>>,

    /// Optional file listing test instance paths (for final evaluation).
    #[serde(default)]
    pub test_instance_file: Option<String>,

    /// Per-run time limit in seconds (passed to the target algorithm).
    pub cutoff_time: f64,

    /// Total wall-clock budget for the tuner in seconds.
    pub tuner_timeout: f64,

    /// What a single run optimizes: `runtime` or `quality`.
    #[serde(default = "default_run_obj")]
    pub run_obj: RunObjective,
    /// PAR-k multiplier for unsuccessful runs under the runtime objective.
    #[serde(default = "default_penalty")]
    pub penalty: f64,

    /// How per-run results are aggregated: `mean` or `median`.
    #[serde(default = "default_overall_obj")]
    pub overall_obj: OverallObjective,

    /// ILS variant: `"focused"`, `"basic"`, or `"random"`.
    #[serde(default = "default_approach")]
    pub approach: String,

    /// Neighbourhood steps per perturbation.
    #[serde(default = "default_perturbation_strength")]
    pub perturbation_strength: usize,

    /// Probability of restarting the ILS home base after each round, as in
    /// ParamILS's `p_restart` (0 = never).  Independent of
    /// `restart_failures`: either trigger fires a restart.
    #[serde(default)]
    pub restart_probability: f64,

    /// Restart the home base after this many consecutive rounds whose local
    /// optimum failed the acceptance criterion (0 = never).  Unlike
    /// `restart_probability`, this adapts to however many rounds the budget
    /// turns out to allow.
    #[serde(default)]
    pub restart_failures: usize,

    /// Where a restart puts the home base: `"incumbent"` (perturb the best
    /// configuration found so far by `restart_strength` steps) or `"random"`
    /// (a uniformly random configuration, as in ParamILS).
    #[serde(default = "default_restart_target")]
    pub restart_target: String,

    /// Perturbation steps a restart applies to the incumbent when
    /// `restart_target` is `"incumbent"`.  0 means `2 * perturbation_strength`;
    /// the resolved value is printed in the debug header.
    #[serde(default)]
    pub restart_strength: usize,

    /// ParamILS's `R`: probe this many random configurations before the first
    /// descent, stepping to any that beats the starting configuration.
    /// Defaults to 0 — the supplied configuration is the starting point, which
    /// is what specializing a strategy handed in by Grackle requires.
    #[serde(default)]
    pub random_probes: usize,

    /// Accept a local optimum that is worse than the home base, as long as it
    /// stays within this relative margin of the *incumbent* (0 = off, i.e. the
    /// ParamILS rule of accepting only an at-least-as-good local optimum).
    /// Measured against the incumbent and not against the home base on
    /// purpose: against the home base the margin compounds, and the search can
    /// then drift downhill without limit.
    #[serde(default)]
    pub acceptance_tolerance: f64,

    /// Initial number of instances used to evaluate each configuration.
    #[serde(default = "default_fidelity")]
    pub initial_fidelity: usize,

    /// Number of instances added when FocusedILS increases evaluation fidelity.
    #[serde(default = "default_fidelity")]
    pub fidelity_step: usize,

    /// Adaptive capping multiplier.
    #[serde(default = "default_bound_multiplier")]
    pub bound_multiplier: f64,

    /// Enable adaptive capping / pruning.
    #[serde(default = "default_pruning")]
    pub pruning: bool,

    /// Enable iterative deepening.
    #[serde(default)]
    pub iterative_deepening: bool,

    /// Iterative deepening: instance-count growth factor (0 < λ_n ≤ 1).
    #[serde(default = "default_lambda")]
    pub lambda_n: f64,

    /// Iterative deepening: cutoff-time growth factor (0 < λ_c ≤ 1).
    #[serde(default = "default_lambda")]
    pub lambda_c: f64,

    /// Iterative deepening: per-phase timeout growth factor (0 < λ_t ≤ 1).
    #[serde(default = "default_lambda")]
    pub lambda_t: f64,

    /// Parallel worker threads (0 = all available cores).
    #[serde(default)]
    pub cores: usize,

    /// Run index / random seed (reserved for future use).
    #[serde(default)]
    pub num_run: u64,

    /// Shuffle instances once, deterministically, before dispatch. Default on
    /// — decorrelates a fixed evaluation-order prefix (fidelity growth,
    /// future-telling's checkpoint simulation) from any difficulty ordering
    /// already present in the instance file. See DONE.md.
    #[serde(default = "default_true")]
    pub instance_shuffle: bool,

    /// Seed for `instance_shuffle`.
    #[serde(default)]
    pub instance_shuffle_seed: u64,

    /// Opt-in: reject a BLS neighbour early once a simulated N-worker replay
    /// of its real per-instance results, checkpointed at
    /// `futell_checkpoint * cutoff_time`, is significantly worse than
    /// the incumbent's own checkpoint. A heuristic prune, off by default —
    /// see DONE.md.
    ///
    /// Scenario key is `futell`.
    #[serde(default, rename = "futell")]
    pub future_telling: bool,

    /// Checkpoint horizon, as a multiple of `cutoff_time`. Scenario key
    /// `futell_checkpoint`.
    #[serde(default = "default_future_telling_checkpoint", rename = "futell_checkpoint")]
    pub future_telling_checkpoint: f64,

    /// Virtual worker count for the checkpoint simulation; `None` resolves to
    /// whatever `cores:` resolved to for this run. Scenario key
    /// `futell_cores`.
    #[serde(default, rename = "futell_cores")]
    pub future_telling_cores: Option<usize>,

    /// Relative margin, same shape as `acceptance_tolerance`, within which a
    /// challenger's checkpoint is still tolerated despite being worse than
    /// the incumbent's. Scenario key `futell_tolerance`.
    #[serde(default, rename = "futell_tolerance")]
    pub future_telling_tolerance: f64,

    /// Path to the SQLite result cache.
    #[serde(default = "default_cache_db")]
    pub cache_db: String,

    /// Disable cache *lookups*: every task is treated as a miss and actually
    /// run, regardless of what `cache_db` already holds. Writes are
    /// unaffected — a result still lands in `results` via `INSERT OR
    /// REPLACE`, so a repeated (strategy, instance) pair simply keeps the
    /// most recent run, same as with caching enabled. For isolating whether
    /// cache hits are skewing something (e.g. a checkpoint mechanism reading
    /// unrealistically-fast cache-hit "runtimes"), not for routine use.
    #[serde(default)]
    pub cache_disable: bool,

    /// Print debug output (new incumbents and their quality).
    #[serde(default)]
    pub debug: bool,

    /// Print every solver wrapper invocation.
    #[serde(default)]
    pub debug_wrapper: bool,

    /// Print every solver result.
    #[serde(default)]
    pub debug_solver: bool,

    /// Write debug output to this file (independent of `debug`).
    #[serde(default)]
    pub debug_log: Option<String>,

    /// Write crash reports (failed solver runs) to this file.
    #[serde(default)]
    pub error_log: Option<String>,
}

impl Scenario {
    /// Build the ILS settings this scenario describes.
    ///
    /// Both front ends go through here so the CLI and the Python bindings
    /// cannot drift apart on how a scenario field is interpreted — in
    /// particular `restart_strength`, which resolves 0 to twice the
    /// perturbation strength, and `restart_target`, which is validated here
    /// rather than silently falling back.
    pub fn ils_options(&self, n_workers: usize, debug: DebugOptions) -> Result<IlsOptions> {
        anyhow::ensure!(
            self.penalty.is_finite() && self.penalty >= 1.0,
            "penalty must be finite and at least 1"
        );
        anyhow::ensure!(
            self.penalty == 1.0 || matches!(self.run_obj, RunObjective::Runtime),
            "penalty requires run_obj: runtime"
        );
        let approach = match self.approach.to_lowercase().as_str() {
            "basic" => Approach::Basic,
            "random" => Approach::Random,
            "focused" => Approach::Focused,
            other => anyhow::bail!("scenario: unknown approach '{other}' (expected focused, basic or random)"),
        };

        let restart_target = match self.restart_target.to_lowercase().as_str() {
            "incumbent" => RestartTarget::Incumbent,
            "random" => RestartTarget::Random,
            other => anyhow::bail!("scenario: unknown restart_target '{other}' (expected incumbent or random)"),
        };

        anyhow::ensure!(
            (0.0..=1.0).contains(&self.restart_probability),
            "scenario: restart_probability must be in [0, 1], got {}",
            self.restart_probability
        );
        anyhow::ensure!(
            self.acceptance_tolerance >= 0.0,
            "scenario: acceptance_tolerance must not be negative, got {}",
            self.acceptance_tolerance
        );
        anyhow::ensure!(
            self.future_telling_checkpoint > 0.0,
            "scenario: futell_checkpoint must be positive, got {}",
            self.future_telling_checkpoint
        );
        anyhow::ensure!(
            self.future_telling_tolerance >= 0.0,
            "scenario: futell_tolerance must not be negative, got {}",
            self.future_telling_tolerance
        );

        if future_telling_needs_shuffle_warning(self.future_telling, self.instance_shuffle) {
            eprintln!(
                "warning: futell: true with instance_shuffle: false — the checkpoint horizon may \
                 not mature until nearly the whole evaluation is already done, unless the instance file is \
                 already difficulty-decorrelated (see DONE.md)"
            );
        }

        let restart_strength = if self.restart_strength == 0 {
            2 * self.perturbation_strength
        } else {
            self.restart_strength
        };
        let future_telling_cores = self.future_telling_cores.unwrap_or(n_workers);

        Ok(IlsOptions {
            approach,
            n_workers,
            perturbation_strength: self.perturbation_strength,
            restart_probability: self.restart_probability,
            restart_failures: self.restart_failures,
            restart_target,
            restart_strength,
            acceptance_tolerance: self.acceptance_tolerance,
            random_probes: self.random_probes,
            initial_fidelity: self.initial_fidelity,
            fidelity_step: self.fidelity_step,
            bound_multiplier: self.bound_multiplier,
            pruning: self.pruning,
            tuner_timeout: self.tuner_timeout,
            run_obj: self.run_obj.clone(),
            penalty: self.penalty,
            overall_obj: self.overall_obj.clone(),
            instance_shuffle: self.instance_shuffle,
            instance_shuffle_seed: self.instance_shuffle_seed,
            future_telling: self.future_telling,
            future_telling_checkpoint: self.future_telling_checkpoint,
            future_telling_cores,
            future_telling_tolerance: self.future_telling_tolerance,
            cache_disable: self.cache_disable,
            debug,
        })
    }

    /// Load a scenario from a YAML file.
    pub fn from_file(path: &str) -> Result<Self> {
        let text = fs::read_to_string(path).with_context(|| format!("Cannot read scenario file: {path}"))?;
        serde_yaml::from_str(&text).with_context(|| format!("Failed to parse scenario YAML: {path}"))
    }

    /// Resolve the instance list from either `instances` or `instance_file`.
    pub fn instance_paths(&self) -> Result<Vec<String>> {
        if let Some(ref list) = self.instances {
            return Ok(list.clone());
        }
        let file = self
            .instance_file
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("scenario: neither 'instance_file' nor 'instances' is set"))?;
        load_instances(file)
    }

    /// Human-readable label for the instance source (for debug output).
    pub fn instance_source_label(&self) -> String {
        if self.instances.is_some() {
            "<inline list>".to_string()
        } else {
            self.instance_file.clone().unwrap_or_else(|| "<none>".to_string())
        }
    }

    /// Resolve and validate the ILS starting configuration.
    ///
    /// Explicit configurations must contain every parameter. If neither form
    /// is supplied, parameter-file defaults preserve the historical behavior.
    pub fn resolve_initial_config(&self, space: &ParamSpace) -> Result<Config> {
        anyhow::ensure!(
            self.initial_config.is_none() || self.initial_config_file.is_none(),
            "scenario: 'initial_config' and 'initial_config_file' are mutually exclusive"
        );

        let config = if let Some(config) = &self.initial_config {
            config.clone()
        } else if let Some(path) = &self.initial_config_file {
            let text =
                fs::read_to_string(path).with_context(|| format!("Cannot read initial configuration file: {path}"))?;
            parse_config_yaml(&text).with_context(|| format!("Failed to parse initial configuration YAML: {path}"))?
        } else {
            space.default_config()
        };

        space.validate_config(&config)?;
        Ok(config)
    }
}

/// Whether the `future_telling: true` + `instance_shuffle: false` combination
/// deserves a startup warning (DONE.md) — not always wrong (a
/// pre-randomized instance file is a legitimate reason for it), but usually a
/// mistake, and there is no way to tell the two apart from here. A plain
/// function so the decision itself is unit-testable without capturing stderr.
fn future_telling_needs_shuffle_warning(future_telling: bool, instance_shuffle: bool) -> bool {
    future_telling && !instance_shuffle
}

fn deserialize_optional_config<'de, D>(deserializer: D) -> std::result::Result<Option<Config>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_yaml::Value>::deserialize(deserializer)?;
    value
        .map(config_from_yaml_value)
        .transpose()
        .map_err(serde::de::Error::custom)
}

fn parse_config_yaml(text: &str) -> Result<Config> {
    let value: serde_yaml::Value = serde_yaml::from_str(text)?;
    config_from_yaml_value(value)
}

fn config_from_yaml_value(value: serde_yaml::Value) -> Result<Config> {
    let mapping = value
        .as_mapping()
        .ok_or_else(|| anyhow::anyhow!("initial configuration must be a YAML mapping"))?;
    let mut config = HashMap::with_capacity(mapping.len());

    for (key, value) in mapping {
        let name = key
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("initial configuration parameter names must be strings"))?;
        let value = match value {
            serde_yaml::Value::String(value) => value.clone(),
            serde_yaml::Value::Bool(value) => value.to_string(),
            serde_yaml::Value::Number(value) => value.to_string(),
            _ => anyhow::bail!("initial configuration value for '{name}' must be a string, number, or boolean"),
        };
        config.insert(name.to_string(), value);
    }

    Ok(config)
}

#[cfg(feature = "python")]
impl pyo3::FromPyObject<'_> for RunObjective {
    fn extract_bound(ob: &pyo3::Bound<'_, pyo3::PyAny>) -> pyo3::PyResult<Self> {
        use pyo3::prelude::PyAnyMethods;
        match ob.extract::<String>()?.to_lowercase().as_str() {
            "runtime" => Ok(RunObjective::Runtime),
            "quality" => Ok(RunObjective::Quality),
            s => Err(pyo3::exceptions::PyValueError::new_err(format!(
                "unknown run_obj '{s}': expected 'runtime' or 'quality'"
            ))),
        }
    }
}

#[cfg(feature = "python")]
impl pyo3::FromPyObject<'_> for OverallObjective {
    fn extract_bound(ob: &pyo3::Bound<'_, pyo3::PyAny>) -> pyo3::PyResult<Self> {
        use pyo3::prelude::PyAnyMethods;
        match ob.extract::<String>()?.to_lowercase().as_str() {
            "mean" => Ok(OverallObjective::Mean),
            "median" => Ok(OverallObjective::Median),
            s => Err(pyo3::exceptions::PyValueError::new_err(format!(
                "unknown overall_obj '{s}': expected 'mean' or 'median'"
            ))),
        }
    }
}

/// Read instance paths from a file: one path per line, blank lines and
/// lines starting with `#` are ignored.
pub fn load_instances(path: &str) -> Result<Vec<String>> {
    let text = fs::read_to_string(path).with_context(|| format!("Cannot read instance file: {path}"))?;
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn space() -> ParamSpace {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "mode {{fast, slow}} [fast]").unwrap();
        writeln!(file, "limit {{1, 2}} [1]").unwrap();
        ParamSpace::from_file(file.path().to_str().unwrap()).unwrap()
    }

    fn scenario(extra: &str) -> Scenario {
        serde_yaml::from_str(&format!(
            "algo: solver\nparamfile: params\ninstances: [one]\ncutoff_time: 1\ntuner_timeout: 2\n{extra}"
        ))
        .unwrap()
    }

    #[test]
    fn resolves_inline_initial_config_with_scalar_values() {
        let scenario = scenario("initial_config:\n  mode: slow\n  limit: 2\n");
        let config = scenario.resolve_initial_config(&space()).unwrap();
        assert_eq!(config["mode"], "slow");
        assert_eq!(config["limit"], "2");
    }

    #[test]
    fn rejects_both_initial_config_forms() {
        let scenario = scenario("initial_config:\n  mode: slow\n  limit: 2\ninitial_config_file: initial.yaml\n");
        assert!(
            scenario
                .resolve_initial_config(&space())
                .unwrap_err()
                .to_string()
                .contains("mutually exclusive")
        );
    }

    #[test]
    fn resolves_initial_config_file() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "mode: slow\nlimit: 2").unwrap();
        let scenario = scenario(&format!("initial_config_file: {:?}\n", file.path().to_str().unwrap()));
        let config = scenario.resolve_initial_config(&space()).unwrap();
        assert_eq!(config["mode"], "slow");
        assert_eq!(config["limit"], "2");
    }

    #[test]
    fn falls_back_to_parameter_defaults() {
        let config = scenario("").resolve_initial_config(&space()).unwrap();
        assert_eq!(config["mode"], "fast");
        assert_eq!(config["limit"], "1");
    }

    #[test]
    fn instance_shuffle_defaults_to_true_with_seed_zero() {
        let s = scenario("");
        assert!(s.instance_shuffle);
        assert_eq!(s.instance_shuffle_seed, 0);
    }

    #[test]
    fn future_telling_defaults_off_with_cores_unresolved() {
        let s = scenario("");
        assert!(!s.future_telling);
        assert_eq!(s.future_telling_checkpoint, 1.0);
        assert_eq!(s.future_telling_cores, None);
        assert_eq!(s.future_telling_tolerance, 0.0);
    }

    /// `futell_cores: null` (unset) must resolve to whatever `cores:`
    /// resolved to for this run, at the same point `ils_options` is built —
    /// no independent default to pick.
    #[test]
    fn future_telling_cores_defaults_to_n_workers() {
        let s = scenario("futell: true\n");
        let options = s.ils_options(7, crate::DebugOptions::default()).unwrap();
        assert_eq!(options.future_telling_cores, 7);
    }

    #[test]
    fn future_telling_cores_override_is_kept() {
        let s = scenario("futell: true\nfutell_cores: 256\n");
        let options = s.ils_options(7, crate::DebugOptions::default()).unwrap();
        assert_eq!(options.future_telling_cores, 256);
    }

    #[test]
    fn future_telling_checkpoint_must_be_positive() {
        let s = scenario("futell_checkpoint: 0.0\n");
        assert!(
            s.ils_options(1, crate::DebugOptions::default())
                .unwrap_err()
                .to_string()
                .contains("futell_checkpoint")
        );
    }

    #[test]
    fn future_telling_tolerance_must_not_be_negative() {
        let s = scenario("futell_tolerance: -0.1\n");
        assert!(
            s.ils_options(1, crate::DebugOptions::default())
                .unwrap_err()
                .to_string()
                .contains("futell_tolerance")
        );
    }

    /// The pre-rename `future_telling*` spelling is no longer accepted (the
    /// alias existed only to carry a handful of already-run smoke-test
    /// scenarios; those are concluded, and `futell*` is the only spelling
    /// from here on) -- it parses as unknown extra keys and every field
    /// falls back to its default rather than picking up the given values.
    #[test]
    fn future_telling_key_no_longer_parses() {
        let s = scenario(
            "future_telling: true\nfuture_telling_checkpoint: 0.5\nfuture_telling_cores: 3\nfuture_telling_tolerance: 0.1\n",
        );
        assert!(!s.future_telling);
        assert_eq!(s.future_telling_checkpoint, 1.0);
        assert_eq!(s.future_telling_cores, None);
        assert_eq!(s.future_telling_tolerance, 0.0);
    }

    /// The startup warning (DONE.md) fires on exactly the one
    /// combination that is usually — not always — a mistake, and stays
    /// silent on the other three.
    #[test]
    fn shuffle_warning_fires_only_for_future_telling_without_shuffle() {
        assert!(future_telling_needs_shuffle_warning(true, false));
        assert!(!future_telling_needs_shuffle_warning(true, true));
        assert!(!future_telling_needs_shuffle_warning(false, true));
        assert!(!future_telling_needs_shuffle_warning(false, false));
    }

    #[test]
    fn penalty_is_runtime_only_and_at_least_one() {
        let opts = |extra| scenario(extra).ils_options(1, crate::DebugOptions::default());
        assert_eq!(opts("").unwrap().penalty, 1.0);
        assert_eq!(opts("penalty: 10").unwrap().penalty, 10.0);
        assert!(opts("penalty: 0").is_err());
        assert!(opts("penalty: 2\nrun_obj: quality").is_err());
    }
}
