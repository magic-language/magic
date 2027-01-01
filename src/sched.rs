use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::vm::{self, BytecodeModule, RuntimeCtx, RuntimeTrap, StepOutcome, Val};

const CONTEXT_QUANTUM: Duration = Duration::from_millis(5);
static CONTEXT_STATE: Mutex<()> = Mutex::new(());
static CONTEXT_CHANGED: Condvar = Condvar::new();

#[derive(Clone, Default)]
pub struct Context(Option<Arc<ContextState>>);

struct ContextState {
    parent: Context,
    start: Instant,
    timeout: Option<Duration>,
    ended: Mutex<Option<Instant>>,
    disconnected: Option<Box<dyn Fn() -> bool + Send + Sync>>,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Context")
    }
}

impl Context {
    pub fn same(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    pub fn child(&self, ms: Option<i64>) -> Self {
        Self::new(self.clone(), ms, None)
    }

    pub fn monitored(disconnected: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self::new(Self::default(), None, Some(Box::new(disconnected)))
    }

    fn new(parent: Self, ms: Option<i64>, disconnected: Option<Box<dyn Fn() -> bool + Send + Sync>>) -> Self {
        let _guard = CONTEXT_STATE.lock().unwrap();
        let start = Instant::now();
        let mut timeout = ms.map(|ms| Duration::from_millis(ms.max(0) as u64));
        if let Some((_, when)) = parent.status(start) {
            return Self(Some(Arc::new(ContextState {
                parent, start, timeout: None, ended: Mutex::new(when), disconnected,
            })));
        }
        if let Some(parent_budget) = parent.budget(start) {
            timeout = Some(timeout.map_or(parent_budget, |own| own.min(parent_budget)));
        }
        Self(Some(Arc::new(ContextState {
            parent, start, timeout, ended: Mutex::default(), disconnected,
        })))
    }

    fn status(&self, now: Instant) -> Option<(&'static str, Option<Instant>)> {
        let mut deadline = None;
        let mut cancellation = None;
        let mut cursor = self.0.as_deref();
        while let Some(state) = cursor {
            if let Some(timeout) = state.timeout {
                if now - state.start >= timeout {
                    let when = state.start + timeout;
                    deadline = Some(deadline.map_or(when, |earlier: Instant| earlier.min(when)));
                }
            }
            let mut ended = state.ended.lock().unwrap();
            if ended.is_none() && state.disconnected.as_ref().is_some_and(|probe| probe()) {
                *ended = Some(now);
            }
            if let Some(when) = *ended {
                cancellation = Some(cancellation.map_or(when, |earlier: Instant| earlier.min(when)));
            }
            cursor = state.parent.0.as_deref();
        }
        if deadline.is_some() && (cancellation.is_none() || deadline <= cancellation) {
            return Some(("deadline exceeded", None));
        }
        cancellation.map(|when| ("cancelled", Some(when)))
    }

    fn budget(&self, now: Instant) -> Option<Duration> {
        self.0.as_ref().and_then(|state| state.timeout.map(|timeout| timeout.saturating_sub(now - state.start)))
    }

    pub fn cancel(&self) {
        let _guard = CONTEXT_STATE.lock().unwrap();
        let now = Instant::now();
        if let Some(state) = &self.0 {
            if self.status(now).is_none() {
                *state.ended.lock().unwrap() = Some(now);
                CONTEXT_CHANGED.notify_all();
            }
        }
    }

    pub fn error(&self) -> Option<&'static str> {
        self.with_status(|status| status)
    }

    pub fn with_status<T>(&self, action: impl FnOnce(Option<&'static str>) -> T) -> T {
        let _guard = CONTEXT_STATE.lock().unwrap();
        action(self.status(Instant::now()).map(|(reason, _)| reason))
    }

    pub fn remaining(&self) -> i64 {
        let _guard = CONTEXT_STATE.lock().unwrap();
        let now = Instant::now();
        if self.status(now).is_some() { return 0; }
        self.budget(now).map_or(-1, |left| left.as_nanos().div_ceil(1_000_000).min(i64::MAX as u128) as i64)
    }

    pub fn sleep(&self, ms: i64) -> Result<(), &'static str> {
        let budget = Duration::from_millis(ms.max(0) as u64);
        let start = Instant::now();
        let mut guard = CONTEXT_STATE.lock().unwrap();
        loop {
            let now = Instant::now();
            if let Some((reason, _)) = self.status(now) { return Err(reason); }
            let left = budget.saturating_sub(now - start);
            if left.is_zero() { return Ok(()); }
            let wait = left.min(self.budget(now).unwrap_or(left));
            guard = CONTEXT_CHANGED.wait_timeout(guard, wait.min(CONTEXT_QUANTUM)).unwrap().0;
        }
    }

    pub fn wait_briefly(&self, dur: Duration) {
        let guard = CONTEXT_STATE.lock().unwrap();
        let now = Instant::now();
        if self.status(now).is_some() {
            return;
        }
        let wait = dur.min(self.budget(now).unwrap_or(dur));
        let _ = CONTEXT_CHANGED.wait_timeout(guard, wait).unwrap();
    }
}

fn worker_thread() -> thread::Builder {
    thread::Builder::new().stack_size(8 * 1024 * 1024)
}

fn start_error(err: std::io::Error) -> RuntimeTrap {
    RuntimeTrap::RuntimeError(format!("cannot start VM worker: {err}"))
}

thread_local! {
    static WORKER_ID: Cell<Option<(u64, usize)>> = const { Cell::new(None) };
}

fn next_scheduler_id() -> u64 {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed) as u64
}

pub struct TaskFrame {
    pub fi: usize,
    pub locals: Vec<Val>,
    pub stack: Vec<Val>,
    pub ip: usize,
}

pub struct ScopeState {
    pending: AtomicUsize,
    failure: Mutex<Option<RuntimeTrap>>,
    done_cv: Condvar,
    parent: Mutex<Option<GreenTask>>,
}

impl ScopeState {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            pending: AtomicUsize::new(0),
            failure: Mutex::new(None),
            done_cv: Condvar::new(),
            parent: Mutex::new(None),
        })
    }

    pub fn inc(&self) {
        self.pending.fetch_add(1, Ordering::AcqRel);
    }

    fn complete(&self, trap: Option<RuntimeTrap>) {
        let mut failure = self.failure.lock().unwrap();
        if let Some(err) = trap {
            failure.get_or_insert(err);
        }
        if self.pending.fetch_sub(1, Ordering::AcqRel) == 1 || failure.is_some() {
            self.done_cv.notify_all();
        }
    }

    fn failed(&self) -> bool {
        self.failure.lock().unwrap().is_some()
    }

    pub fn pending(&self) -> bool {
        self.pending.load(Ordering::Acquire) != 0
    }

    pub fn park_parent(&self, task: GreenTask) -> Result<(), GreenTask> {
        let mut parent = self.parent.lock().unwrap();
        if self.pending() && !self.failed() {
            *parent = Some(task);
            Ok(())
        } else {
            Err(task)
        }
    }

    pub fn failure(&self) -> Option<RuntimeTrap> {
        self.failure.lock().unwrap().clone()
    }

    pub fn wait_until(&self, deadline: Option<(Instant, u64)>) -> Option<RuntimeTrap> {
        let mut g = self.failure.lock().unwrap();
        while self.pending.load(Ordering::Acquire) > 0 && g.is_none() {
            if let Some((dl, ms)) = deadline {
                let rem = dl.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    return Some(RuntimeTrap::Timeout(ms));
                }
                let (next, _) = self.done_cv.wait_timeout(g, rem).unwrap();
                g = next;
            } else {
                g = self.done_cv.wait(g).unwrap();
            }
        }
        g.clone()
    }
}

pub type ContextTransfer = Arc<Mutex<Option<Result<Val, &'static str>>>>;

pub struct GreenTask {
    pub frames: Vec<TaskFrame>,
    pub allow_io: bool,
    pub scope: Arc<ScopeState>,
    pub state: Arc<Mutex<vm::TaskState>>,
    pub recv_deadline: Option<Instant>,
    pub chan_transfer: Option<ContextTransfer>,
    pub scopes: Vec<Arc<ScopeState>>,
    pub active_locks: Vec<(Arc<VmMutex>, usize, usize)>,
}

struct VmMutexInner {
    locked: bool,
    val: Val,
    waiters: VecDeque<(GreenTask, usize, usize)>,
}

pub struct VmMutex {
    inner: Mutex<VmMutexInner>,
    cv: Condvar,
}

impl std::fmt::Debug for VmMutex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mutex")
    }
}

impl VmMutex {
    pub fn new(val: Val) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(VmMutexInner { locked: false, val, waiters: VecDeque::new() }),
            cv: Condvar::new(),
        })
    }

    pub fn try_lock_green(
        self: &Arc<Self>,
        task: GreenTask,
        frame_idx: usize,
        slot: usize,
    ) -> Result<(Val, GreenTask), ()> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.locked {
            inner.locked = true;
            let val = std::mem::replace(&mut inner.val, Val::Void);
            Ok((val, task))
        } else {
            inner.waiters.push_back((task, frame_idx, slot));
            Err(())
        }
    }

    pub fn lock_blocking(
        &self,
        sched: Option<&Scheduler>,
        scope: Option<&ScopeState>,
        mut advance: impl FnMut() -> Result<(), RuntimeTrap>,
    ) -> Result<Val, RuntimeTrap> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if !inner.locked {
                inner.locked = true;
                return Ok(std::mem::replace(&mut inner.val, Val::Void));
            }
            if let Some(sc) = scope {
                if sc.failed() {
                    return Err(RuntimeTrap::RuntimeError("task failed while waiting on mutex".into()));
                }
            }
            if sched.is_some_and(|s| s.is_local()) {
                drop(inner);
                advance()?;
                inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            } else {
                inner = self.cv.wait(inner).unwrap_or_else(|e| e.into_inner());
            }
        }
    }

    pub fn unlock(self: &Arc<Self>, new_val: Val, sched: Option<&Scheduler>) {
        let wake = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = sched {
                if let Some((mut waiter, frame_idx, slot)) = inner.waiters.pop_front() {
                    if let Some(frame) = waiter.frames.get_mut(frame_idx) {
                        frame.locals[slot] = new_val;
                        frame.ip += 1;
                    }
                    waiter.active_locks.push((Arc::clone(self), frame_idx, slot));
                    Some((s, waiter))
                } else {
                    inner.val = new_val;
                    inner.locked = false;
                    self.cv.notify_one();
                    None
                }
            } else {
                inner.val = new_val;
                inner.locked = false;
                self.cv.notify_one();
                None
            }
        };
        if let Some((s, waiter)) = wake {
            s.push_task(waiter);
        }
    }
}

type Transfer = Arc<Mutex<Option<Result<Val, &'static str>>>>;

enum ChanWaiter {
    Green(GreenTask),
    Context(Context, Transfer),
}

impl ChanWaiter {
    fn available(&self) -> bool {
        match self {
            Self::Green(_) => true,
            Self::Context(ctx, transfer) => {
                if let Some((reason, _)) = ctx.status(Instant::now()) {
                    *transfer.lock().unwrap() = Some(Err(reason));
                    false
                } else {
                    true
                }
            }
        }
    }

    fn complete(self, val: Val, sched: &Scheduler) {
        match self {
            Self::Green(mut task) => {
                let frame = task.frames.last_mut().unwrap();
                frame.stack.push(val);
                frame.ip += 1;
                sched.push_task(task);
            }
            Self::Context(_, transfer) => *transfer.lock().unwrap() = Some(Ok(val)),
        }
    }

    fn is_transfer(&self, transfer: &Transfer) -> bool {
        matches!(self, Self::Context(_, current) if Arc::ptr_eq(current, transfer))
    }
}

struct ChanInner {
    buf: VecDeque<Val>,
    cap: usize,
    send_waiters: VecDeque<(Val, ChanWaiter)>,
    recv_waiters: VecDeque<ChanWaiter>,
}

impl ChanInner {
    fn send(&mut self, val: Val, sched: &Scheduler) -> Result<(), Val> {
        while let Some(waiter) = self.recv_waiters.pop_front() {
            if waiter.available() {
                waiter.complete(val, sched);
                return Ok(());
            }
        }
        if self.buf.len() < self.cap {
            self.buf.push_back(val);
            Ok(())
        } else {
            Err(val)
        }
    }

    fn recv(&mut self, sched: &Scheduler) -> Option<Val> {
        let buffered = self.buf.pop_front();
        while let Some((queued, waiter)) = self.send_waiters.pop_front() {
            if !waiter.available() { continue; }
            let result = if matches!(waiter, ChanWaiter::Green(_)) { Val::Void } else { Val::Bool(true) };
            waiter.complete(result, sched);
            if let Some(val) = buffered {
                self.buf.push_back(queued);
                return Some(val);
            }
            return Some(queued);
        }
        buffered
    }
}

pub struct Channel {
    inner: Mutex<ChanInner>,
    cv: Condvar,
}

impl std::fmt::Debug for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Channel")
    }
}

impl Channel {
    pub fn new(cap: usize) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(ChanInner {
                buf: VecDeque::with_capacity(cap.min(1024)),
                cap,
                send_waiters: VecDeque::new(),
                recv_waiters: VecDeque::new(),
            }),
            cv: Condvar::new(),
        })
    }

    pub fn try_send_green(&self, val: Val, task: GreenTask, sched: &Scheduler) -> Result<GreenTask, ()> {
        let mut inner = self.inner.lock().unwrap();
        let _commit = CONTEXT_STATE.lock().unwrap();
        if let Err(val) = inner.send(val, sched) {
            inner.send_waiters.push_back((val, ChanWaiter::Green(task)));
            return Err(());
        }
        self.cv.notify_all();
        Ok(task)
    }

    pub fn try_recv_green(&self, task: GreenTask, sched: &Scheduler) -> Result<(Val, GreenTask), ()> {
        let mut inner = self.inner.lock().unwrap();
        let _commit = CONTEXT_STATE.lock().unwrap();
        if let Some(val) = inner.recv(sched) {
            self.cv.notify_all();
            return Ok((val, task));
        }
        inner.recv_waiters.push_back(ChanWaiter::Green(task));
        Err(())
    }

    pub fn try_recv_now(&self, sched: &Scheduler) -> Option<Val> {
        let mut inner = self.inner.lock().unwrap();
        let _commit = CONTEXT_STATE.lock().unwrap();
        let val = inner.recv(sched);
        self.cv.notify_all();
        val
    }

    pub fn wait_briefly(&self, dur: Duration) {
        let inner = self.inner.lock().unwrap();
        if !inner.buf.is_empty() || !inner.send_waiters.is_empty() {
            return;
        }
        let _ = self.cv.wait_timeout(inner, dur).unwrap();
    }

    pub fn recv_timeout_blocking(
        &self,
        timeout_ms: i64,
        sched: &Scheduler,
        scope: Option<&ScopeState>,
        mut advance: impl FnMut() -> Result<(), RuntimeTrap>,
    ) -> Result<Option<Val>, RuntimeTrap> {
        let budget = Duration::from_millis(timeout_ms.max(0) as u64);
        let start = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        loop {
            {
                let _commit = CONTEXT_STATE.lock().unwrap();
                if let Some(val) = inner.recv(sched) {
                    self.cv.notify_all();
                    return Ok(Some(val));
                }
            }
            let remaining = budget.saturating_sub(start.elapsed());
            if remaining.is_zero() { return Ok(None); }
            if sched.is_local() {
                drop(inner);
                if sched.has_queued() { advance()?; }
                else { thread::sleep(remaining.min(Duration::from_millis(2))); }
                inner = self.inner.lock().unwrap();
            } else {
                if let Some(err) = scope.and_then(|scope| scope.failure.lock().unwrap().clone()) {
                    return Err(err);
                }
                inner = self.cv.wait_timeout(inner, remaining.min(Duration::from_millis(10))).unwrap().0;
            }
        }
    }

    pub fn cancel_waiters(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.send_waiters.clear();
        inner.recv_waiters.clear();
        self.cv.notify_all();
    }

    fn wait_for_channel<'a>(
        &'a self,
        inner: MutexGuard<'a, ChanInner>,
        scope: Option<&ScopeState>,
        sched: &Scheduler,
        advance: &mut impl FnMut() -> Result<(), RuntimeTrap>,
    ) -> Result<MutexGuard<'a, ChanInner>, RuntimeTrap> {
        if sched.is_local() {
            drop(inner);
            advance()?;
            return Ok(self.inner.lock().unwrap());
        }
        if let Some(scope) = scope {
            if let Some(err) = scope.failure.lock().unwrap().clone() {
                return Err(err);
            }
            Ok(self.cv.wait_timeout(inner, Duration::from_millis(10)).unwrap().0)
        } else {
            Ok(self.cv.wait(inner).unwrap())
        }
    }

    pub fn send_blocking(
        &self,
        mut val: Val,
        sched: &Scheduler,
        scope: Option<&ScopeState>,
        mut advance: impl FnMut() -> Result<(), RuntimeTrap>,
    ) -> Result<(), RuntimeTrap> {
        let mut inner = self.inner.lock().unwrap();
        loop {
            {
                let _commit = CONTEXT_STATE.lock().unwrap();
                match inner.send(val, sched) {
                    Ok(()) => {
                        self.cv.notify_all();
                        return Ok(());
                    }
                    Err(pending) => val = pending,
                }
            }
            inner = self.wait_for_channel(inner, scope, sched, &mut advance)?;
        }
    }

    pub fn recv_blocking(
        &self,
        sched: &Scheduler,
        scope: Option<&ScopeState>,
        mut advance: impl FnMut() -> Result<(), RuntimeTrap>,
    ) -> Result<Val, RuntimeTrap> {
        let mut inner = self.inner.lock().unwrap();
        loop {
            {
                let _commit = CONTEXT_STATE.lock().unwrap();
                if let Some(val) = inner.recv(sched) {
                    self.cv.notify_all();
                    return Ok(val);
                }
            }
            inner = self.wait_for_channel(inner, scope, sched, &mut advance)?;
        }
    }

    pub fn transfer_ctx(&self, ctx: Context, val: Option<Val>, sched: &Scheduler) -> Result<Val, &'static str> {
        let transfer = Arc::new(Mutex::new(None));
        let mut inner = self.inner.lock().unwrap();
        {
            let _commit = CONTEXT_STATE.lock().unwrap();
            if let Some((reason, _)) = ctx.status(Instant::now()) { return Err(reason); }
            let waiter = ChanWaiter::Context(ctx.clone(), Arc::clone(&transfer));
            if let Some(val) = val {
                match inner.send(val, sched) {
                    Ok(()) => {
                        self.cv.notify_all();
                        return Ok(Val::Bool(true));
                    }
                    Err(val) => inner.send_waiters.push_back((val, waiter)),
                }
            } else if let Some(val) = inner.recv(sched) {
                self.cv.notify_all();
                return Ok(val);
            } else {
                inner.recv_waiters.push_back(waiter);
            }
            self.cv.notify_all();
        }
        loop {
            {
                let _commit = CONTEXT_STATE.lock().unwrap();
                if let Some(result) = transfer.lock().unwrap().take() { return result; }
                if let Some((reason, _)) = ctx.status(Instant::now()) {
                    inner.send_waiters.retain(|(_, waiter)| !waiter.is_transfer(&transfer));
                    inner.recv_waiters.retain(|waiter| !waiter.is_transfer(&transfer));
                    return Err(reason);
                }
            }
            inner = self.cv.wait_timeout(inner, CONTEXT_QUANTUM).unwrap().0;
        }
    }

    pub fn start_transfer_ctx(
        &self,
        ctx: Context,
        val: Option<Val>,
        sched: &Scheduler,
    ) -> Result<Result<Val, &'static str>, ContextTransfer> {
        let transfer = Arc::new(Mutex::new(None));
        let mut inner = self.inner.lock().unwrap();
        let _commit = CONTEXT_STATE.lock().unwrap();
        if let Some((reason, _)) = ctx.status(Instant::now()) {
            return Ok(Err(reason));
        }
        let waiter = ChanWaiter::Context(ctx, Arc::clone(&transfer));
        if let Some(val) = val {
            match inner.send(val, sched) {
                Ok(()) => {
                    self.cv.notify_all();
                    return Ok(Ok(Val::Bool(true)));
                }
                Err(val) => inner.send_waiters.push_back((val, waiter)),
            }
        } else if let Some(val) = inner.recv(sched) {
            self.cv.notify_all();
            return Ok(Ok(val));
        } else {
            inner.recv_waiters.push_back(waiter);
        }
        self.cv.notify_all();
        Err(transfer)
    }

    pub fn poll_transfer_ctx(
        &self,
        ctx: &Context,
        transfer: &ContextTransfer,
    ) -> Option<Result<Val, &'static str>> {
        let mut inner = self.inner.lock().unwrap();
        let _commit = CONTEXT_STATE.lock().unwrap();
        if let Some(result) = transfer.lock().unwrap().take() {
            return Some(result);
        }
        if let Some((reason, _)) = ctx.status(Instant::now()) {
            inner.send_waiters.retain(|(_, waiter)| !waiter.is_transfer(transfer));
            inner.recv_waiters.retain(|waiter| !waiter.is_transfer(transfer));
            return Some(Err(reason));
        }
        None
    }

    pub fn wait_ctx_briefly(&self, dur: Duration) {
        let inner = self.inner.lock().unwrap();
        let _ = self.cv.wait_timeout(inner, dur).unwrap();
    }
}

struct WorkerDeque {
    q: Mutex<VecDeque<GreenTask>>,
}

impl WorkerDeque {
    fn new() -> Self {
        Self { q: Mutex::new(VecDeque::new()) }
    }

    fn push_local(&self, task: GreenTask) {
        self.q.lock().unwrap().push_back(task);
    }

    fn push_batch(&self, tasks: impl IntoIterator<Item = GreenTask>) {
        let mut g = self.q.lock().unwrap();
        g.extend(tasks);
    }

    fn pop_local(&self) -> Option<GreenTask> {
        self.q.lock().unwrap().pop_back()
    }

    fn push_local_yield(&self, task: GreenTask) {
        self.q.lock().unwrap().push_front(task);
    }

    fn try_steal_batch(&self, out: &mut Vec<GreenTask>) -> usize {
        let Ok(mut g) = self.q.try_lock() else { return 0 };
        let len = g.len();
        if len == 0 {
            return 0;
        }
        let n = (len / 2).max(1).min(32);
        for _ in 0..n {
            if let Some(t) = g.pop_front() {
                out.push(t);
            }
        }
        out.len()
    }
}

pub struct Scheduler {
    id: u64,
    workers: Vec<Arc<WorkerDeque>>,
    global: Arc<Mutex<VecDeque<GreenTask>>>,
    queued: Arc<AtomicUsize>,
    wake_mu: Arc<Mutex<()>>,
    wake_cv: Arc<Condvar>,
    shutdown: Arc<AtomicBool>,
    tasks_executed: Arc<AtomicUsize>,
    tasks_stolen: Arc<AtomicUsize>,
    num_workers: usize,
    handles: Mutex<Vec<JoinHandle<()>>>,
    deadline: Option<(Instant, u64)>,
    tcp: Arc<crate::vm::TcpHandles>,
}

impl Scheduler {
    fn new(num_workers: usize, deadline: Option<(Instant, u64)>, tcp: Arc<crate::vm::TcpHandles>) -> Arc<Self> {
        let mut workers = Vec::with_capacity(num_workers);
        for _ in 0..num_workers {
            workers.push(Arc::new(WorkerDeque::new()));
        }
        Arc::new(Self {
            id: next_scheduler_id(),
            workers,
            global: Arc::new(Mutex::new(VecDeque::new())),
            queued: Arc::new(AtomicUsize::new(0)),
            wake_mu: Arc::new(Mutex::new(())),
            wake_cv: Arc::new(Condvar::new()),
            shutdown: Arc::new(AtomicBool::new(false)),
            tasks_executed: Arc::new(AtomicUsize::new(0)),
            tasks_stolen: Arc::new(AtomicUsize::new(0)),
            num_workers,
            handles: Mutex::new(Vec::new()),
            deadline,
            tcp,
        })
    }

    pub fn local() -> Arc<Self> {
        Self::new(0, None, Arc::default())
    }

    pub(crate) fn tcp(&self) -> &Arc<crate::vm::TcpHandles> {
        &self.tcp
    }

    pub fn deadline(&self) -> Option<(Instant, u64)> {
        self.deadline
    }

    pub fn is_local(&self) -> bool {
        self.num_workers == 0
    }

    pub fn has_queued(&self) -> bool {
        self.queued.load(Ordering::Acquire) > 0
    }

    pub fn next_local(&self) -> Option<GreenTask> {
        let task = self.global.lock().unwrap().pop_front()?;
        self.queued.fetch_sub(1, Ordering::Relaxed);
        Some(task)
    }

    pub fn finish_local(&self, scope: &ScopeState) {
        self.finish_task(scope, None);
    }

    fn finish_task(&self, scope: &ScopeState, trap: Option<RuntimeTrap>) {
        self.tasks_executed.fetch_add(1, Ordering::Relaxed);
        scope.complete(trap);
        if !scope.pending() || scope.failed() {
            if let Some(parent) = scope.parent.lock().unwrap().take() {
                self.push_task(parent);
            }
        }
    }

    #[allow(dead_code)]
    pub fn start_with_deadline(
        module: Arc<BytecodeModule>,
        deadline: Option<(Instant, u64)>,
    ) -> Result<Arc<Self>, RuntimeTrap> {
        Self::start_with_tcp(module, deadline, Arc::default())
    }

    pub(crate) fn start_with_tcp(
        module: Arc<BytecodeModule>,
        deadline: Option<(Instant, u64)>,
        tcp: Arc<crate::vm::TcpHandles>,
    ) -> Result<Arc<Self>, RuntimeTrap> {
        let num_workers = configured_workers();
        let sched = Self::new(num_workers, deadline, tcp);
        let mut handles = Vec::with_capacity(num_workers);
        for wid in 0..num_workers {
            let s = Arc::clone(&sched);
            let m = Arc::clone(&module);
            match worker_thread().spawn(move || worker_loop(wid, m, s)) {
                Ok(h) => handles.push(h),
                Err(err) => {
                    sched.shutdown.store(true, Ordering::Release);
                    sched.wake_cv.notify_all();
                    for h in handles {
                        let _ = h.join();
                    }
                    return Err(start_error(err));
                }
            }
        }
        *sched.handles.lock().unwrap() = handles;
        Ok(sched)
    }

    pub fn push_task(&self, task: GreenTask) {
        self.queued.fetch_add(1, Ordering::Release);
        let local = WORKER_ID.with(|c| c.get()).and_then(|(sid, wid)| {
            (sid == self.id && !self.is_local() && wid < self.workers.len()).then_some(wid)
        });
        if let Some(wid) = local {
            self.workers[wid].push_local(task);
        } else {
            self.global.lock().unwrap().push_back(task);
        }
        self.wake_cv.notify_one();
    }

    pub fn spawn_in_scope(&self, m: &BytecodeModule, fi: usize, args: Vec<Val>, allow_io: bool, scope: &Arc<ScopeState>) {
        scope.inc();
        let chunk = &m.chunks[fi];
        let mut locals = vec![Val::Void; chunk.locals];
        for (i, a) in args.into_iter().enumerate() {
            locals[i] = a;
        }
        let task = GreenTask {
            frames: vec![TaskFrame { fi, locals, stack: Vec::with_capacity(16), ip: 0 }],
            allow_io,
            scope: Arc::clone(scope),
            state: Arc::new(Mutex::new(vm::TaskState::default())),
            recv_deadline: None,
            chan_transfer: None,
            scopes: Vec::new(),
            active_locks: Vec::new(),
        };
        self.push_task(task);
    }

    pub fn stats_executed(&self) -> i64 {
        self.tasks_executed.load(Ordering::Relaxed) as i64
    }

    pub fn stats_stolen(&self) -> i64 {
        self.tasks_stolen.load(Ordering::Relaxed) as i64
    }

    pub fn stats_workers(&self) -> i64 {
        self.num_workers.max(1) as i64
    }

    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.tcp.shutdown();
        {
            let _g = self.wake_mu.lock().unwrap();
            self.wake_cv.notify_all();
        }
        let handles: Vec<JoinHandle<()>> = self.handles.lock().unwrap().drain(..).collect();
        for h in handles {
            let _ = h.join();
        }
    }
}

fn next_rand(state: &mut u64) -> usize {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x as usize
}

fn worker_loop(wid: usize, module: Arc<BytecodeModule>, sched: Arc<Scheduler>) {
    WORKER_ID.with(|c| c.set(Some((sched.id, wid))));
    let mut rt = RuntimeCtx::new_worker(Arc::clone(&sched));
    let mut rng = (wid as u64 + 1).wrapping_mul(0x9e3779b97f4a7c15);
    let mut stolen_buf: Vec<GreenTask> = Vec::with_capacity(32);
    let n = sched.num_workers;

    loop {
        let mut next_task = sched.workers[wid].pop_local();

        if next_task.is_none() {
            let start = next_rand(&mut rng) % n;
            for step in 0..n {
                let victim = (start + step) % n;
                if victim == wid {
                    continue;
                }
                stolen_buf.clear();
                let count = sched.workers[victim].try_steal_batch(&mut stolen_buf);
                if count > 0 {
                    sched.tasks_stolen.fetch_add(count, Ordering::Relaxed);
                    next_task = stolen_buf.pop();
                    if !stolen_buf.is_empty() {
                        sched.workers[wid].push_batch(stolen_buf.drain(..));
                    }
                    break;
                }
            }
        }

        if next_task.is_none() {
            let mut g = sched.global.lock().unwrap();
            if !g.is_empty() {
                let take = (g.len() / n).clamp(1, 64);
                next_task = g.pop_front();
                for _ in 1..take {
                    if let Some(t) = g.pop_front() {
                        stolen_buf.push(t);
                    }
                }
                drop(g);
                if !stolen_buf.is_empty() {
                    sched.workers[wid].push_batch(stolen_buf.drain(..));
                    sched.wake_cv.notify_one();
                }
            }
        }

        if let Some(task) = next_task {
            sched.queued.fetch_sub(1, Ordering::Relaxed);
            if task.scope.failed() || sched.shutdown.load(Ordering::Acquire) {
                sched.finish_task(&task.scope, None);
                continue;
            }
            let task_state = Arc::clone(&task.state);
            let mut state = task_state.lock().unwrap();
            rt.swap_task_arena(&mut state);
            let outcome = vm::step_task(&module, task, &mut rt, 256);
            rt.swap_task_arena(&mut state);
            drop(state);
            match outcome {
                StepOutcome::Done(scope) => {
                    sched.finish_task(&scope, rt.trap.take());
                }
                StepOutcome::Yield(t) => {
                    sched.queued.fetch_add(1, Ordering::Release);
                    sched.workers[wid].push_local_yield(t);
                    sched.wake_cv.notify_one();
                }
                StepOutcome::Suspended => {}
            }
            continue;
        }

        if sched.shutdown.load(Ordering::Acquire) {
            break;
        }

        let g = sched.wake_mu.lock().unwrap();
        if sched.queued.load(Ordering::Acquire) == 0 && !sched.shutdown.load(Ordering::Acquire) {
            let _ = sched.wake_cv.wait_timeout(g, Duration::from_millis(2)).unwrap();
        }
    }
    WORKER_ID.with(|c| c.set(None));
}

pub(crate) fn scheduler_width() -> i64 {
    configured_workers() as i64
}

fn configured_workers() -> usize {
    if let Ok(value) = std::env::var("MAGIC_THREADS") {
        if let Ok(n) = value.trim().parse::<usize>() {
            if n > 0 {
                return n.min(256);
            }
        }
    }
    thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 256)
}

pub fn cpu_threads() -> usize {
    thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 256)
}

pub fn parallel_map_vm(m: &Arc<BytecodeModule>, items: &[Val], cb: &Val) -> Result<Vec<Val>, RuntimeTrap> {
    let len = items.len();
    if len == 0 {
        return Ok(Vec::new());
    }
    let threads = cpu_threads().min(len);
    let chunk = (len + threads - 1) / threads;
    let mut out = vec![Val::Void; len];
    let failure = Mutex::new(None);
    thread::scope(|s| {
        for (in_chunk, out_chunk) in items.chunks(chunk).zip(out.chunks_mut(chunk)) {
            let m_ref = Arc::clone(m);
            let cb_clone = cb.clone();
            let failure = &failure;
            worker_thread().spawn_scoped(s, move || {
                let mut rt = RuntimeCtx::new_host();
                for (src, dst) in in_chunk.iter().zip(out_chunk.iter_mut()) {
                    *dst = vm::call_callback(&m_ref, &cb_clone, src.clone(), false, &mut rt);
                    if let Some(err) = rt.trap.take() {
                        failure.lock().unwrap().get_or_insert(err);
                        return;
                    }
                }
            }).map_err(start_error)?;
        }
        Ok::<_, RuntimeTrap>(())
    })?;
    failure.into_inner().unwrap().map_or(Ok(out), Err)
}

pub fn parallel_map_with_vm(m: &Arc<BytecodeModule>, items: &[Val], workers: i64, cb: &Val) -> Result<Vec<Val>, RuntimeTrap> {
    if workers < 1 {
        return Err(RuntimeTrap::RuntimeError("workers must be >= 1".into()));
    }
    let len = items.len();
    if len == 0 {
        return Ok(Vec::new());
    }
    let active = workers.min(len as i64).min(256) as usize;
    let chunk = (len + active - 1) / active;
    let mut out = vec![Val::Void; len];
    let failure = Mutex::new(None);
    thread::scope(|s| {
        for (in_chunk, out_chunk) in items.chunks(chunk).zip(out.chunks_mut(chunk)) {
            let m_ref = Arc::clone(m);
            let cb_clone = cb.clone();
            let failure = &failure;
            worker_thread().spawn_scoped(s, move || {
                let mut rt = RuntimeCtx::new_host();
                for (src, dst) in in_chunk.iter().zip(out_chunk.iter_mut()) {
                    *dst = vm::call_callback(&m_ref, &cb_clone, src.clone(), false, &mut rt);
                    if let Some(err) = rt.trap.take() {
                        failure.lock().unwrap().get_or_insert(err);
                        return;
                    }
                }
            }).map_err(start_error)?;
        }
        Ok::<_, RuntimeTrap>(())
    })?;
    failure.into_inner().unwrap().map_or(Ok(out), Err)
}

pub fn parallel_sum_vm(m: &Arc<BytecodeModule>, n: i64, cb: &Val) -> Result<i64, RuntimeTrap> {
    if n <= 0 {
        return Ok(0);
    }
    let total = n as usize;
    let threads = cpu_threads().min(total);
    let chunk = (total + threads - 1) / threads;
    let mut partials = vec![(0i128, 0i128, 0i128); threads];
    let failure = Mutex::new(None);
    thread::scope(|s| {
        for (tid, slot) in partials.iter_mut().enumerate() {
            let start = tid * chunk;
            let end = ((tid + 1) * chunk).min(total);
            let m_ref = Arc::clone(m);
            let cb_clone = cb.clone();
            let failure = &failure;
            worker_thread().spawn_scoped(s, move || {
                let mut rt = RuntimeCtx::new_host();
                let (mut acc, mut low, mut high) = (0i128, 0i128, 0i128);
                for i in start..end {
                    let v = vm::call_callback(&m_ref, &cb_clone, Val::Int(i as i64), false, &mut rt);
                    if let Some(err) = rt.trap.take() {
                        failure.lock().unwrap().get_or_insert(err);
                        return;
                    }
                    match v.as_i64() {
                        Ok(n) => {
                            acc += i128::from(n);
                            low = low.min(acc);
                            high = high.max(acc);
                        }
                        Err(err) => {
                            failure.lock().unwrap().get_or_insert(err);
                            return;
                        }
                    }
                }
                *slot = (acc, low, high);
            }).map_err(start_error)?;
        }
        Ok::<_, RuntimeTrap>(())
    })?;
    if let Some(err) = failure.into_inner().unwrap() {
        return Err(err);
    }
    let mut sum = 0i128;
    for (delta, low, high) in partials {
        if sum + low < i128::from(i64::MIN) || sum + high > i128::from(i64::MAX) {
            return Err(RuntimeTrap::RuntimeError("integer overflow in `parallel_sum`".into()));
        }
        sum += delta;
    }
    Ok(sum as i64)
}
