//! Parameter space: parse `.params` files (same format as `param_reader.rb`).
//!
//! Format recap:
//!   alpha {1.01, 1.066, 1.189} [1.189]          # discrete domain, default value
//!   child {a, b} [a] | parent in {val1}          # conditional: only active when parent=val1
//!   {alpha=1.01, rho=0}                          # forbidden combination

use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap};

/// A configuration is a map from parameter name → value string.
pub type Config = HashMap<String, String>;

/// Serialize a complete configuration as a deterministically ordered YAML mapping.
pub fn config_to_yaml(config: &Config) -> Result<String> {
    let ordered: BTreeMap<&str, &str> = config
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    serde_yaml::to_string(&ordered).context("failed to serialize configuration as YAML")
}

/// A single parameter: its name, ordered domain, default, and optional condition.
#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub domain: Vec<String>,
    pub default: String,
    pub condition: Option<Condition>,
}

/// `child_param | parent_param in {val1, val2}`
#[derive(Debug, Clone)]
pub struct Condition {
    pub parent: String,
    pub allowed_values: Vec<String>,
}

/// Forbidden combination: a set of `(param, value)` pairs that must not all be active together.
pub type Forbidden = Vec<(String, String)>;

/// Parsed parameter space.
#[derive(Debug, Default)]
pub struct ParamSpace {
    pub params: Vec<Param>,
    pub forbidden: Vec<Forbidden>,
}

impl ParamSpace {
    pub fn from_file(path: &str) -> Result<Self> {
        let content = std::fs::read_to_string(path).with_context(|| format!("failed to read params file: {path}"))?;

        let mut params: Vec<Param> = Vec::new();
        let mut forbidden: Vec<Forbidden> = Vec::new();

        for (lineno, raw) in content.lines().enumerate() {
            let line = strip_comment(raw).trim().to_string();
            if line.is_empty() {
                continue;
            }

            let has_brace = line.contains('{');
            let has_bracket = line.contains('[');
            let has_pipe = line.contains('|');

            if !has_brace {
                continue;
            }

            if !has_bracket && !has_pipe {
                // Forbidden combo: {p1=v1, p2=v2, ...}
                if let (Some(open), Some(close)) = (line.find('{'), line.rfind('}')) {
                    let combo: Forbidden = line[open + 1..close]
                        .split(',')
                        .filter_map(|part| {
                            let mut it = part.trim().splitn(2, '=');
                            let k = it.next()?.trim().to_string();
                            let v = it.next()?.trim().to_string();
                            if k.is_empty() {
                                return None;
                            }
                            Some((k, v))
                        })
                        .collect();
                    if !combo.is_empty() {
                        forbidden.push(combo);
                    }
                }
                continue;
            }

            if !has_bracket {
                // Might be a standalone condition line: "name | parent in {values}"
                // (condition declared separately from the param definition, as used by some
                // param files like params-eprover.txt)
                if has_pipe {
                    let pipe_idx = line.find('|').unwrap();
                    let name_part = line[..pipe_idx].trim();
                    if !name_part.contains('{') && !name_part.is_empty() {
                        let cond_str = line[pipe_idx + 1..].trim();
                        let cond = parse_condition_str(cond_str)
                            .with_context(|| format!("line {}: malformed condition '{cond_str}'", lineno + 1))?;
                        // A condition the space cannot hold is an error, not a no-op: a
                        // dropped condition silently makes a parameter active everywhere.
                        let p = params.iter_mut().find(|p| p.name == name_part).with_context(|| {
                            format!(
                                "line {}: condition for '{name_part}', which is not defined above it",
                                lineno + 1
                            )
                        })?;
                        anyhow::ensure!(
                            p.condition.is_none(),
                            "line {}: second condition for '{name_part}' (only one condition per parameter is supported)",
                            lineno + 1
                        );
                        p.condition = Some(cond);
                    }
                }
                continue;
            }

            // Param line: name {domain} [default] | optional condition
            let (param_part, cond_str): (&str, Option<&str>) = if has_pipe {
                let pipe_idx = line.find('|').unwrap();
                (line[..pipe_idx].trim(), Some(line[pipe_idx + 1..].trim()))
            } else {
                (line.as_str(), None)
            };

            let open_brace = match param_part.find('{') {
                Some(i) => i,
                None => continue,
            };
            let close_brace = match param_part.find('}') {
                Some(i) => i,
                None => continue,
            };
            let open_bracket = match param_part.find('[') {
                Some(i) => i,
                None => continue,
            };
            let close_bracket = match param_part.find(']') {
                Some(i) => i,
                None => continue,
            };

            let name = param_part[..open_brace].trim().to_string();
            if name.is_empty() {
                continue;
            }

            let domain: Vec<String> = param_part[open_brace + 1..close_brace]
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();

            let default = param_part[open_bracket + 1..close_bracket].trim().to_string();

            if !domain.contains(&default) {
                anyhow::bail!(
                    "line {}: default '{}' not in domain {:?} for param '{}'",
                    lineno + 1,
                    default,
                    domain,
                    name
                );
            }

            let condition = cond_str
                .map(|cond| {
                    parse_condition_str(cond)
                        .with_context(|| format!("line {}: malformed condition '{cond}'", lineno + 1))
                })
                .transpose()?;

            params.push(Param {
                name,
                domain,
                default,
                condition,
            });
        }

        Ok(ParamSpace { params, forbidden })
    }

    /// Default configuration: every param at its default value.
    pub fn default_config(&self) -> Config {
        self.params
            .iter()
            .map(|p| (p.name.clone(), p.default.clone()))
            .collect()
    }

    /// Validate that `config` contains exactly one in-domain value for every parameter.
    pub fn validate_config(&self, config: &Config) -> Result<()> {
        for name in config.keys() {
            anyhow::ensure!(
                self.params.iter().any(|p| &p.name == name),
                "unknown parameter '{name}' in initial configuration"
            );
        }

        for param in &self.params {
            let value = config
                .get(&param.name)
                .with_context(|| format!("initial configuration is missing parameter '{}'", param.name))?;
            anyhow::ensure!(
                param.domain.contains(value),
                "initial configuration value '{}' is not in domain {:?} for parameter '{}'",
                value,
                param.domain,
                param.name
            );
        }

        anyhow::ensure!(
            !self.is_forbidden(config),
            "initial configuration matches a forbidden parameter combination"
        );
        Ok(())
    }

    /// Return only params that are active for `config`.
    ///
    /// A param is active when it has no condition, or when its parent param is
    /// also active and the parent's value is in the allowed set.  Iterates until
    /// stable to handle transitive conditionals.
    pub fn active_params<'a>(&'a self, config: &Config) -> Vec<&'a Param> {
        let n = self.params.len();
        let mut active = vec![true; n];
        loop {
            let mut changed = false;
            for i in 0..n {
                if !active[i] {
                    continue;
                }
                if let Some(cond) = &self.params[i].condition {
                    let parent_active = self
                        .params
                        .iter()
                        .enumerate()
                        .any(|(j, p)| active[j] && p.name == cond.parent);
                    let parent_val_ok = config
                        .get(&cond.parent)
                        .is_some_and(|v| cond.allowed_values.contains(v));
                    if !parent_active || !parent_val_ok {
                        active[i] = false;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        self.params
            .iter()
            .enumerate()
            .filter(|(i, _)| active[*i])
            .map(|(_, p)| p)
            .collect()
    }

    /// Returns true if `config` matches any forbidden combination.
    pub fn is_forbidden(&self, config: &Config) -> bool {
        'outer: for combo in &self.forbidden {
            for (param, val) in combo {
                if config.get(param) != Some(val) {
                    continue 'outer;
                }
            }
            return true;
        }
        false
    }
}

/// Parse `"parent in {val1, val2, ...}"` into a `Condition`.  Returns `None`
/// if the string doesn't match that pattern.
fn parse_condition_str(cond: &str) -> Option<Condition> {
    let in_pos = cond.find(" in ")?;
    let parent = cond[..in_pos].trim().to_string();
    let vals_open = cond.find('{')?;
    let vals_close = cond.rfind('}')?;
    let allowed_values: Vec<String> = cond[vals_open + 1..vals_close]
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if parent.is_empty() || allowed_values.is_empty() {
        return None;
    }
    Some(Condition { parent, allowed_values })
}

fn strip_comment(line: &str) -> &str {
    match line.find('#') {
        Some(idx) => &line[..idx],
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAPS: &str = "\
alpha {1.01, 1.066, 1.126, 1.189, 1.256, 1.326, 1.4} [1.189] #comment
rho {0, 0.17, 0.333, 0.5, 0.666, 0.83, 1} [0.5]
ps {0, 0.033, 0.066, 0.1, 0.133, 0.166, 0.2} [0.1]
wp {0, 0.01, 0.02, 0.03, 0.04, 0.05, 0.06} [0.03]
";

    const WITH_COND_AND_FORBIDDEN: &str = "\
mode {fast, slow} [fast]
thresh {1, 2, 3} [2] | mode in {slow}
{mode=fast, thresh=1}
";

    fn try_parse(text: &str) -> Result<ParamSpace> {
        let path = {
            use std::io::Write;
            let mut f = tempfile::NamedTempFile::new().unwrap();
            f.write_all(text.as_bytes()).unwrap();
            f.into_temp_path()
        };
        ParamSpace::from_file(path.to_str().unwrap())
    }

    #[test]
    fn example_param_files_parse() {
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        let mut checked = 0;
        for dir in std::fs::read_dir(&examples).unwrap() {
            let dir = dir.unwrap().path();
            if !dir.is_dir() {
                continue;
            }
            for file in std::fs::read_dir(&dir).unwrap() {
                let file = file.unwrap().path();
                let name = file.file_name().unwrap().to_string_lossy().to_string();
                if name.starts_with("params") && name.ends_with(".txt") {
                    ParamSpace::from_file(file.to_str().unwrap()).unwrap_or_else(|e| panic!("{name}: {e:#}"));
                    checked += 1;
                }
            }
        }
        assert!(checked > 0);
    }

    #[test]
    fn standalone_condition() {
        let space = parse("mode {fast, slow} [fast]\nthresh {1, 2, 3} [2]\nthresh | mode in {slow}\n");
        let thresh = space.params.iter().find(|p| p.name == "thresh").unwrap();
        assert!(thresh.condition.is_some());
    }

    #[test]
    fn standalone_condition_for_undefined_param_is_an_error() {
        let err = try_parse("mode {fast, slow} [fast]\nthresh | mode in {slow}\nthresh {1, 2} [1]\n")
            .err()
            .unwrap();
        assert!(format!("{err:#}").contains("not defined above it"), "{err:#}");
    }

    #[test]
    fn second_condition_is_an_error() {
        let err = try_parse("mode {fast, slow} [fast]\nthresh {1, 2} [1] | mode in {slow}\nthresh | mode in {fast}\n")
            .err()
            .unwrap();
        assert!(format!("{err:#}").contains("second condition"), "{err:#}");
    }

    #[test]
    fn malformed_standalone_condition_is_an_error() {
        let err = try_parse("mode {fast, slow} [fast]\nthresh {1, 2} [1]\nthresh | mode is {slow}\n")
            .err()
            .unwrap();
        assert!(format!("{err:#}").contains("malformed condition"), "{err:#}");
    }

    fn parse(text: &str) -> ParamSpace {
        let path = {
            use std::io::Write;
            let mut f = tempfile::NamedTempFile::new().unwrap();
            f.write_all(text.as_bytes()).unwrap();
            f.into_temp_path()
        };
        ParamSpace::from_file(path.to_str().unwrap()).unwrap()
    }

    #[test]
    fn saps_params() {
        let space = parse(SAPS);
        assert_eq!(space.params.len(), 4);
        let alpha = &space.params[0];
        assert_eq!(alpha.name, "alpha");
        assert_eq!(alpha.domain.len(), 7);
        assert_eq!(alpha.default, "1.189");
        assert!(alpha.condition.is_none());
        assert!(space.forbidden.is_empty());
    }

    #[test]
    fn conditional_param() {
        let space = parse(WITH_COND_AND_FORBIDDEN);
        let thresh = space.params.iter().find(|p| p.name == "thresh").unwrap();
        let cond = thresh.condition.as_ref().unwrap();
        assert_eq!(cond.parent, "mode");
        assert_eq!(cond.allowed_values, vec!["slow"]);
    }

    #[test]
    fn forbidden_combo() {
        let space = parse(WITH_COND_AND_FORBIDDEN);
        assert_eq!(space.forbidden.len(), 1);
        assert_eq!(
            space.forbidden[0],
            vec![
                ("mode".to_string(), "fast".to_string()),
                ("thresh".to_string(), "1".to_string()),
            ]
        );
    }

    #[test]
    fn active_params_conditional() {
        let space = parse(WITH_COND_AND_FORBIDDEN);
        let mut config: Config = [
            ("mode".to_string(), "fast".to_string()),
            ("thresh".to_string(), "2".to_string()),
        ]
        .into();
        // thresh is only active when mode=slow
        let active = space.active_params(&config);
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].name, "mode");

        config.insert("mode".to_string(), "slow".to_string());
        let active = space.active_params(&config);
        assert_eq!(active.len(), 2);
    }

    #[test]
    fn is_forbidden_check() {
        let space = parse(WITH_COND_AND_FORBIDDEN);
        let config: Config = [
            ("mode".to_string(), "fast".to_string()),
            ("thresh".to_string(), "1".to_string()),
        ]
        .into();
        assert!(space.is_forbidden(&config));

        let config2: Config = [
            ("mode".to_string(), "slow".to_string()),
            ("thresh".to_string(), "1".to_string()),
        ]
        .into();
        assert!(!space.is_forbidden(&config2));
    }

    #[test]
    fn default_config() {
        let space = parse(SAPS);
        let cfg = space.default_config();
        assert_eq!(cfg["alpha"], "1.189");
        assert_eq!(cfg["rho"], "0.5");
    }

    #[test]
    fn validate_complete_config() {
        let space = parse(WITH_COND_AND_FORBIDDEN);
        let config: Config = [
            ("mode".to_string(), "slow".to_string()),
            ("thresh".to_string(), "2".to_string()),
        ]
        .into();
        space.validate_config(&config).unwrap();
    }

    #[test]
    fn validate_config_rejects_missing_unknown_and_invalid_values() {
        let space = parse(WITH_COND_AND_FORBIDDEN);

        let missing: Config = [("mode".to_string(), "slow".to_string())].into();
        assert!(
            space
                .validate_config(&missing)
                .unwrap_err()
                .to_string()
                .contains("missing parameter 'thresh'")
        );

        let unknown: Config = [
            ("mode".to_string(), "slow".to_string()),
            ("thresh".to_string(), "2".to_string()),
            ("other".to_string(), "x".to_string()),
        ]
        .into();
        assert!(
            space
                .validate_config(&unknown)
                .unwrap_err()
                .to_string()
                .contains("unknown parameter 'other'")
        );

        let invalid: Config = [
            ("mode".to_string(), "slow".to_string()),
            ("thresh".to_string(), "4".to_string()),
        ]
        .into();
        assert!(
            space
                .validate_config(&invalid)
                .unwrap_err()
                .to_string()
                .contains("not in domain")
        );
    }

    #[test]
    fn config_yaml_is_sorted_and_preserves_string_values() {
        let config: Config = [
            ("zeta".to_string(), "true".to_string()),
            ("alpha".to_string(), "0.25".to_string()),
        ]
        .into();
        assert_eq!(config_to_yaml(&config).unwrap(), "alpha: '0.25'\nzeta: 'true'\n");
    }
}
