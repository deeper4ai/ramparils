# 🐍 Python API

For PAR10 use `scenario.update(run_obj="runtime", penalty=10)` with a
five-field wrapper. Use the same `cache_db` and problem paths as the CLI
to [share measurements](cli.md#sharing-a-cache). The extension and CLI
must both support outcomes. Rebuild both when upgrading from 0.3.0.

```python
import ramparils
```

The Python extension provides a single function, `specialize`, that runs ILS from an initial
strategy and returns the best configuration found within the time budget. The variant is whatever
`scenario["approach"]` selects — `focused` by default, `basic` to score every candidate on the
whole instance set.  It is a
native Rust extension built with PyO3, so there is no subprocess overhead — the ILS loop,
parallel evaluation, and SQLite cache all run in-process.  All tuning options are passed as
fields in the `scenario` dict, matching the YAML keys documented in the [CLI reference](cli.md).

## 🐏 `specialize`

```python
ramparils.specialize(strategy, scenario) -> dict[str, str]
```

Specialize a strategy on a set of benchmark instances using ILS.

Runs Iterated Local Search starting from `strategy`, evaluating `(configuration, instance)` pairs
in parallel, and returns the best configuration found within the time budget. Results may be
cached in SQLite when `cache_db` names a file.

Cache entries are keyed only by the active configuration and instance path. Use a separate
cache when the algorithm command, cutoff, objective, solver version, wrapper behavior, or random
seed changes. Reusing an incompatible cache can silently return stale results.

### 📥 Arguments

**`strategy`** — `dict[str, str]`

Initial parameter configuration as `{name: value}` strings.  Must contain every parameter
defined in `scenario["paramfile"]`.  Values are strings even for numeric parameters
(e.g. `"1.189"`).

**`scenario`** — `dict`

Tuning scenario.  All keys match the YAML fields in the [CLI reference](cli.md).

**Required keys:**

| Key | Type | Description |
|-----|------|-------------|
| `algo` | str | Command to invoke the target algorithm. Invoked as `<algo> <instance> <cutoff_time> -p1 v1 …` |
| `paramfile` | str | Path to the `.params` file describing the parameter space. |
| `cutoff_time` | float | Per-run time limit in seconds, passed to the target algorithm. |
| `tuner_timeout` | float | Total wall-clock budget for the tuner in seconds. |

At least one of the following must be supplied to specify instances:

| Key | Type | Description |
|-----|------|-------------|
| `instances` | list[str] | List of instance paths directly. |
| `instance_file` | str | Path to a text file with one instance path per line. |

If both are present, `instances` takes precedence. Relative paths are resolved
from the Python process's current working directory, not from the parameter or
instance-list file.

**Optional keys** (all have defaults matching the CLI):

| Key | Default | Description |
|-----|---------|-------------|
| `run_obj` | `"runtime"` | Numeric value to minimise: `"runtime"` or `"quality"`. Convert maximisation objectives to costs in the wrapper. |
| `penalty` | `1` | PAR-k multiplier for runtime scoring. Use a finite value of at least 1. Values above 1 require explicit [wrapper outcomes](../reference/protocol.md). |
| `overall_obj` | `"mean"` | `"mean"` or `"median"`. |
| `approach` | `"focused"` | `"focused"`, `"basic"`, or `"random"`; `random` is ParamILS's `pert_rand` random-restart baseline. |
| `perturbation_strength` | `4` | Neighbourhood steps per perturbation. |
| `restart_probability` | `0.0` | ParamILS's `p_restart`: chance of restarting the home base after a round. |
| `restart_failures` | `0` | Restart the home base after this many consecutive rejected local optima. |
| `restart_target` | `"incumbent"` | `"incumbent"` (perturb the best configuration by `restart_strength`) or `"random"`. |
| `restart_strength` | `0` | Steps a restart applies to the incumbent; `0` means `2 * perturbation_strength`. |
| `acceptance_tolerance` | `0.0` | Accept a worse local optimum within this relative margin of the incumbent. |
| `random_probes` | `0` | ParamILS's `R`: random configurations probed before the first descent; `0` starts from the supplied strategy only. |
| `initial_fidelity` | `1` | Initial instances per configuration in FocusedILS, capped by the instance count. |
| `fidelity_step` | `1` | Instances added at each FocusedILS fidelity increase. |
| `bound_multiplier` | `10.0` | Adaptive capping multiplier. |
| `pruning` | `True` | Enable adaptive capping. |
| `iterative_deepening` | `False` | Enable iterative deepening. |
| `lambda_n` | `0.5` | Iterative deepening instance-count factor. |
| `lambda_c` | `0.5` | Iterative deepening cutoff-time factor. |
| `lambda_t` | `0.5` | Iterative deepening timeout factor. |
| `cores` | `0` | Parallel workers; `0` uses all available cores. |
| `num_run` | `0` | Run index / random seed (reserved). |
| `instance_shuffle` | `True` | Shuffle instances once, deterministically, before dispatch. Changes real evaluation order for any scenario that doesn't opt out; set `False` if the instance list is already randomized. |
| `instance_shuffle_seed` | `0` | Seed for `instance_shuffle`. |
| `futell` | `False` | Reject a BLS neighbour early once a simulated N-worker replay of its real per-instance results is significantly worse, at an early checkpoint, than the incumbent's own. A heuristic prune (can reject a config that would have gone on to win), off by default. |
| `futell_checkpoint` | `1.0` | Checkpoint horizon, as a multiple of `cutoff_time`. |
| `futell_cores` | `None` | Virtual worker count for the checkpoint simulation; `None` uses whatever `cores` resolved to. |
| `futell_tolerance` | `0.0` | Relative margin, same shape as `acceptance_tolerance`, within which a worse checkpoint is still tolerated. |
| `cache_db` | `":memory:"` | Path to the SQLite cache. Defaults to in-memory (not persisted). Set to a file path to share results across calls. Results retain their execution cutoff for safe reuse across iterative-deepening phases. |
| `cache_disable` | `False` | Disable cache *lookups*: every task is treated as a miss and actually run, no matter what `cache_db` already holds. Writes still happen, subject to the usual keep-existing-unless-upgrading-a-timeout policy. For isolating whether cache hits are skewing something, not for routine use. |
| `debug` | `False` | Print new incumbents, scores, and accepted argument changes to stderr. |
| `debug_wrapper` | `False` | Print every solver invocation. |
| `debug_solver` | `False` | Print every solver result. |
| `debug_log` | `None` | Write debug output to this file. |
| `error_log` | `None` | Write failed solver runs to this file. |
| `test_instance_file` | `None` | Reserved for future use. |

FocusedILS uses the first N entries from `instances` or `instance_file` while
fidelity grows, after `instance_shuffle` (on by default) reorders the list
once, deterministically.

### 📤 Returns

`dict[str, str]` — The best configuration found.  Only *active* parameters are included
(inactive conditional parameters are omitted).

### ⚠️ Raises

`RuntimeError` — If the scenario is invalid, the instance list is empty, the paramfile cannot
be parsed, the cache cannot be opened, or `strategy` is not a valid starting configuration (a
parameter missing or unknown, a value outside its domain, or a forbidden combination); the
strategy is checked before the first evaluation, as the CLI checks `initial_config`.

## 🧪 Example

```python
import ramparils

result = ramparils.specialize(
    strategy={
        "alpha": "1.189",
        "rho":   "0.5",
        "ps":    "0.1",
        "wp":    "0.03",
    },
    scenario={
        # Required
        "algo":          "ruby /path/to/saps_wrapper.rb",
        "paramfile":     "/path/to/saps.params",
        "instances":     [
            "/path/to/instances/inst1.cnf",
            "/path/to/instances/inst2.cnf",
        ],
        "cutoff_time":   5.0,
        "tuner_timeout": 120.0,
        # Optional — defaults shown
        "cache_db":      "/tmp/ramparils_cache.db",
        "cores":         0,       # 0 = all available
        "approach":      "focused",
        "debug":         False,
    },
)

print("Best config found:")
for k, v in sorted(result.items()):
    print(f"  {k} = {v}")
```

See `examples/saps_python.py` for a runnable example.
