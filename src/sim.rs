use std::sync::Arc;
use std::time::Instant;

use crate::ast::Type;
use crate::mir::MirProgram;
use crate::vm::{self, BytecodeModule, RuntimeCtx, SplitMix64, Val};

#[derive(Debug, Clone, Copy)]
pub struct SimConfig {
    pub seed: u64,
    pub runs: usize,
    pub steps: usize,
    pub actors: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct SimStepEvent {
    pub actor: i64,
    pub action: i64,
    pub clock_ms: i64,
    pub drop_net: bool,
}

pub struct SimSuccess {
    pub runs: usize,
    pub total_states: usize,
    pub seed: u64,
    pub actors: i64,
    pub steps: usize,
    pub elapsed_ms: f64,
}

pub struct SimFailure {
    pub failing_seed: u64,
    pub run_index: usize,
    pub total_states: usize,
    pub original_len: usize,
    pub shrunk_trace: Vec<SimStepEvent>,
    pub error: String,
    pub elapsed_ms: f64,
}

pub enum SimOutcome {
    Passed(SimSuccess),
    Failed(SimFailure),
}

struct SimHandles {
    init_fi: usize,
    step_fi: usize,
    inv_fi: usize,
    num_actions: i64,
}

fn resolve_handles(mir: &MirProgram, bm: &Arc<BytecodeModule>) -> Result<SimHandles, String> {
    let Some(init_fn) = mir.funcs.iter().find(|f| f.name == "sim_init") else {
        return Err("missing required function `fn sim_init(actors: i64) -> <State>`".into());
    };
    if init_fn.params.len() != 1 || init_fn.params[0].ty != Type::I64 || init_fn.ret == Type::Void {
        return Err(format!(
            "`sim_init` must have signature `fn sim_init(actors: i64) -> <State>`, found {} param(s) returning {}",
            init_fn.params.len(),
            init_fn.ret.display()
        ));
    }
    let state_ty = &init_fn.ret;

    let Some(step_fn) = mir.funcs.iter().find(|f| f.name == "sim_step") else {
        return Err(format!(
            "missing required function `fn sim_step(state: {}, actor: i64, action: i64, clock_ms: i64, drop_net: bool) -> {}`",
            state_ty.display(),
            state_ty.display()
        ));
    };
    let step_ok = step_fn.params.len() == 5
        && step_fn.params[0].ty == *state_ty
        && step_fn.params[1].ty == Type::I64
        && step_fn.params[2].ty == Type::I64
        && step_fn.params[3].ty == Type::I64
        && step_fn.params[4].ty == Type::Bool
        && step_fn.ret == *state_ty;
    if !step_ok {
        return Err(format!(
            "`sim_step` must have signature `fn sim_step(state: {}, actor: i64, action: i64, clock_ms: i64, drop_net: bool) -> {}`",
            state_ty.display(),
            state_ty.display()
        ));
    }

    let Some(inv_fn) = mir.funcs.iter().find(|f| f.name == "sim_invariant") else {
        return Err(format!(
            "missing required function `fn sim_invariant(state: {}) -> bool`",
            state_ty.display()
        ));
    };
    let inv_ok = inv_fn.params.len() == 1
        && inv_fn.params[0].ty == *state_ty
        && inv_fn.ret == Type::Bool;
    if !inv_ok {
        return Err(format!(
            "`sim_invariant` must have signature `fn sim_invariant(state: {}) -> bool`",
            state_ty.display()
        ));
    }

    let num_actions = if let Some(act_fn) = mir.funcs.iter().find(|f| f.name == "sim_actions") {
        if !act_fn.params.is_empty() || act_fn.ret != Type::I64 {
            return Err("`sim_actions` must have signature `fn sim_actions() -> i64`".into());
        }
        let act_fi = bm.func_index["sim_actions"];
        let v = vm::exec_func_checked(bm, act_fi, &[], false)
            .map_err(|e| format!("`sim_actions()` trapped: {e}"))?;
        let n = v.as_i64().map_err(|_| "`sim_actions()` did not return i64".to_string())?;
        if n < 1 {
            return Err(format!("`sim_actions()` must return >= 1, got {n}"));
        }
        n
    } else {
        4
    };

    Ok(SimHandles {
        init_fi: bm.func_index["sim_init"],
        step_fi: bm.func_index["sim_step"],
        inv_fi: bm.func_index["sim_invariant"],
        num_actions,
    })
}

fn generate_trace(run_seed: u64, steps: usize, actors: i64, num_actions: i64) -> Vec<SimStepEvent> {
    let mut rng = SplitMix64::new(run_seed);
    let mut clock_ms: i64 = 1000;
    let mut trace = Vec::with_capacity(steps);
    let mut prev: Option<(i64, i64)> = None;
    for _ in 0..steps {
        let (actor, action) = if let Some((pa, pact)) = prev {
            if (rng.next_u64() % 100) < 15 {
                (pa, pact)
            } else {
                (rng.range_i64(0, actors - 1), rng.range_i64(0, num_actions - 1))
            }
        } else {
            (rng.range_i64(0, actors - 1), rng.range_i64(0, num_actions - 1))
        };
        let delta = if (rng.next_u64() % 5) == 0 {
            0
        } else {
            rng.range_i64(1, 500)
        };
        clock_ms = clock_ms.saturating_add(delta);
        let drop_net = (rng.next_u64() % 4) == 0;
        trace.push(SimStepEvent { actor, action, clock_ms, drop_net });
        prev = Some((actor, action));
    }
    trace
}

fn format_trap(t: vm::RuntimeTrap) -> String {
    match t {
        vm::RuntimeTrap::Exit(code) => format!("exited with status {code}"),
        vm::RuntimeTrap::FuelExhausted => "[fuel_exhausted] CPU fuel exhausted".into(),
        vm::RuntimeTrap::Timeout(ms) => format!("timed out after {ms} ms"),
        vm::RuntimeTrap::ArenaOom(msg) => format!("[arena_oom] {msg}"),
        vm::RuntimeTrap::AssertFailed(msg) => msg,
        vm::RuntimeTrap::RuntimeError(msg) => msg,
    }
}

fn exec_trace_count(
    bm: &Arc<BytecodeModule>,
    handles: &SimHandles,
    actors: i64,
    trace: &[SimStepEvent],
) -> Result<usize, (Option<usize>, usize, String)> {
    let mut rt = RuntimeCtx::new_test(Some(1000));
    let mut state = vm::exec_func_ctx(bm, handles.init_fi, &[Val::Int(actors)], false, &mut rt);
    if let Some(trap) = rt.trap.take() {
        return Err((None, 0, format!("sim_init trapped: {}", format_trap(trap))));
    }
    let init_ok = vm::exec_func_ctx(bm, handles.inv_fi, &[state.clone()], false, &mut rt);
    if let Some(trap) = rt.trap.take() {
        return Err((None, 0, format!("sim_invariant trapped after sim_init: {}", format_trap(trap))));
    }
    match init_ok {
        Val::Bool(true) => {}
        Val::Bool(false) => return Err((None, 0, "sim_invariant returned false after sim_init".into())),
        _ => return Err((None, 0, "sim_invariant did not return bool".into())),
    }

    let mut explored = 0usize;
    for (idx, ev) in trace.iter().enumerate() {
        explored += 1;
        rt.fake_clock_ms = Some(ev.clock_ms);
        state = vm::exec_func_ctx(
            bm,
            handles.step_fi,
            &[
                state,
                Val::Int(ev.actor),
                Val::Int(ev.action),
                Val::Int(ev.clock_ms),
                Val::Bool(ev.drop_net),
            ],
            false,
            &mut rt,
        );
        if let Some(trap) = rt.trap.take() {
            return Err((Some(idx), explored, format!("sim_step trapped: {}", format_trap(trap))));
        }
        let inv_val = vm::exec_func_ctx(bm, handles.inv_fi, &[state.clone()], false, &mut rt);
        if let Some(trap) = rt.trap.take() {
            return Err((Some(idx), explored, format!("sim_invariant trapped: {}", format_trap(trap))));
        }
        match inv_val {
            Val::Bool(true) => {}
            Val::Bool(false) => return Err((Some(idx), explored, "sim_invariant returned false".into())),
            _ => return Err((Some(idx), explored, "sim_invariant did not return bool".into())),
        }
    }
    Ok(explored)
}

fn shrink_trace(
    bm: &Arc<BytecodeModule>,
    handles: &SimHandles,
    actors: i64,
    initial: &[SimStepEvent],
    initial_err: String,
) -> (Vec<SimStepEvent>, String) {
    if let Err((_, _, e)) = exec_trace_count(bm, handles, actors, &[]) {
        return (Vec::new(), e);
    }
    let mut minimal = initial.to_vec();
    let mut cur_err = initial_err;

    let mut chunk = minimal.len() / 2;
    while chunk >= 2 {
        let mut start = 0usize;
        while start < minimal.len() {
            let end = (start + chunk).min(minimal.len());
            let mut cand = Vec::with_capacity(minimal.len() - (end - start));
            cand.extend_from_slice(&minimal[..start]);
            cand.extend_from_slice(&minimal[end..]);
            if !cand.is_empty() {
                if let Err((fail_idx, _, e)) = exec_trace_count(bm, handles, actors, &cand) {
                    if let Some(fi) = fail_idx {
                        cand.truncate(fi + 1);
                    }
                    minimal = cand;
                    cur_err = e;
                    continue;
                }
            }
            start += chunk;
        }
        chunk /= 2;
    }

    loop {
        let mut removed = false;
        let mut i = 0usize;
        while i < minimal.len() {
            let mut cand = Vec::with_capacity(minimal.len() - 1);
            cand.extend_from_slice(&minimal[..i]);
            cand.extend_from_slice(&minimal[i + 1..]);
            if let Err((fail_idx, _, e)) = exec_trace_count(bm, handles, actors, &cand) {
                if let Some(fi) = fail_idx {
                    cand.truncate(fi + 1);
                } else {
                    return (Vec::new(), e);
                }
                minimal = cand;
                cur_err = e;
                removed = true;
            } else {
                i += 1;
            }
        }
        if !removed {
            break;
        }
    }

    for i in 0..minimal.len() {
        if minimal[i].drop_net {
            let mut cand = minimal.clone();
            cand[i].drop_net = false;
            if let Err((_, _, e)) = exec_trace_count(bm, handles, actors, &cand) {
                minimal = cand;
                cur_err = e;
            }
        }
    }

    (minimal, cur_err)
}

pub fn run_sim(
    mir: &MirProgram,
    bm: &Arc<BytecodeModule>,
    cfg: SimConfig,
) -> Result<SimOutcome, String> {
    if cfg.actors < 1 {
        return Err(format!("--actors must be >= 1, got {}", cfg.actors));
    }
    if cfg.runs < 1 {
        return Err(format!("--runs must be >= 1, got {}", cfg.runs));
    }
    if cfg.steps < 1 {
        return Err(format!("--steps must be >= 1, got {}", cfg.steps));
    }
    let handles = resolve_handles(mir, bm)?;
    let t0 = Instant::now();
    let mut total_states = 0usize;

    for run_index in 0..cfg.runs {
        let run_seed = cfg.seed.wrapping_add(run_index as u64);
        let trace = generate_trace(run_seed, cfg.steps, cfg.actors, handles.num_actions);
        match exec_trace_count(bm, &handles, cfg.actors, &trace) {
            Ok(explored) => {
                total_states += explored;
            }
            Err((fail_idx, explored, err)) => {
                total_states += explored;
                let prefix = match fail_idx {
                    Some(fi) => &trace[..=fi],
                    None => &[],
                };
                let (shrunk_trace, shrunk_err) = shrink_trace(bm, &handles, cfg.actors, prefix, err);
                return Ok(SimOutcome::Failed(SimFailure {
                    failing_seed: run_seed,
                    run_index,
                    total_states,
                    original_len: prefix.len(),
                    shrunk_trace,
                    error: shrunk_err,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                }));
            }
        }
    }

    Ok(SimOutcome::Passed(SimSuccess {
        runs: cfg.runs,
        total_states,
        seed: cfg.seed,
        actors: cfg.actors,
        steps: cfg.steps,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
    }))
}
