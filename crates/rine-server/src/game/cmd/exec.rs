//! Command execution queue, a port of vanilla `ExecutionContext`,
//! `BuildContexts`, `ExecuteCommand`, `ContinuationTask`, `CallFunction`
//! and `Frame`. Same ordering, fork/return semantics and limits
//! (`maxCommandChainLength`, `maxCommandForkCount`), so `execute`,
//! functions and `return` behave exactly like vanilla.

use super::source::Source;
use super::{Executor, Modifier};
use crate::game::Game;
use rine_command::{CmdError, Chain};
use rine_protocol::text::Text;
use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};

#[inline]
fn rule_int(rules: &super::rules::GameRules, slot: &OnceLock<Option<usize>>, name: &str, default: i32) -> i32 {
    let idx = *slot.get_or_init(|| super::rules::GameRules::index(name));
    match idx.map(|i| rules.get(i)) {
        Some(super::rules::Value::Int(v)) => v,
        Some(super::rules::Value::Bool(b)) => b as i32,
        None => default,
    }
}

#[inline]
fn is_direct_exec(g: &Game, chain: &Chain) -> bool {
    g.exec.tracer.is_none()
        && chain.modifiers.is_empty()
        && chain.executable.command.is_none_or(|n| !matches!(g.cmds.executor(n), Some(Executor::Custom(_))))
}

/// `CommandResultCallback` (defined in `source` so `Source` stays at the base layer).
pub use super::source::Callback;

pub fn chain_cb(first: &Callback, second: &Callback) -> Callback {
    match (first, second) {
        (None, s) => s.clone(),
        (f, None) => f.clone(),
        (Some(a), Some(b)) => {
            let (a, b) = (a.clone(), b.clone());
            Some(Arc::new(move |g: &mut Game, ok, v| {
                a(g, ok, v);
                b(g, ok, v);
            }))
        }
    }
}

pub fn call_cb(g: &mut Game, cb: &Callback, ok: bool, v: i32) {
    if let Some(f) = cb {
        f(g, ok, v);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameControl {
    /// Top frame at depth 0: discard clears the whole queue.
    ClearAll,
    /// Discard every queued entry at this depth or deeper.
    DiscardFrom(u32),
}

#[derive(Clone)]
pub struct Frame {
    pub depth: u32,
    pub ret: Callback,
    pub control: FrameControl,
}

impl Frame {
    pub fn return_success(&self, g: &mut Game, v: i32) {
        call_cb(g, &self.ret, true, v);
    }
    pub fn return_failure(&self, g: &mut Game) {
        call_cb(g, &self.ret, false, 0);
    }
    pub fn discard(&self, g: &mut Game) {
        match self.control {
            FrameControl::ClearAll => g.exec.queue.clear(),
            FrameControl::DiscardFrom(d) => g.exec.discard_at_depth_or_higher(d),
        }
    }
}

/// `ChainModifiers`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods(u8);
impl Mods {
    pub const FORKED: u8 = 1;
    pub const RETURN: u8 = 2;
    pub fn forked(self) -> bool {
        self.0 & Self::FORKED != 0
    }
    pub fn is_return(self) -> bool {
        self.0 & Self::RETURN != 0
    }
    pub fn set_forked(self) -> Self {
        Mods(self.0 | Self::FORKED)
    }
    pub fn set_return(self) -> Self {
        Mods(self.0 | Self::RETURN)
    }
}

/// One line of an instantiated function (`UnboundEntryAction`).
#[derive(Clone)]
pub struct FnLine {
    pub input: Arc<str>,
    pub chain: Arc<Chain>,
}

/// `InstantiatedFunction`.
pub struct Function {
    pub id: String,
    pub lines: Vec<FnLine>,
}

pub enum Action {
    /// `BuildContexts` (TopLevel / Unbound / Continuation).
    Build { input: Arc<str>, chain: Arc<Chain>, stage: usize, mods: Mods, original: Source, sources: Vec<Source> },
    /// `ExecuteCommand` bound to a source.
    Execute { input: Arc<str>, mods: Mods, chain: Arc<Chain>, source: Source },
    /// `ContinuationTask` over the lines of a function, bound to a source.
    Lines { lines: Arc<Function>, index: usize, source: Source },
    /// `ContinuationTask` over sources for one executable stage.
    ExecEach { input: Arc<str>, mods: Mods, chain: Arc<Chain>, sources: Arc<Vec<Source>>, index: usize },
    /// `CallFunction` bound to a source.
    Call { func: Arc<Function>, cb: Callback, return_parent: bool, source: Source },
    /// `FallthroughTask`.
    Fallthrough,
    /// Arbitrary task run in the entry's frame (`IsolatedCall` producers,
    /// custom executors).
    Task(Box<dyn FnOnce(&mut Game, &Frame) + Send>),
}

pub struct Entry {
    pub frame: Frame,
    pub action: Action,
}

pub const MAX_QUEUE: usize = 10_000_000;

/// Vanilla `TraceCallbacks` / `DebugCommand.Tracer` output collector.
#[derive(Default)]
pub struct Tracer {
    out: String,
    last_indent: u32,
    waiting_for_result: bool,
}

impl Tracer {
    pub fn new() -> Self {
        Self::default()
    }

    fn indent(&mut self, value: u32) {
        for _ in 0..=value {
            self.out.push_str("    ");
        }
    }

    fn indent_and_save(&mut self, value: u32) {
        self.indent(value);
        self.last_indent = value;
    }

    fn new_line(&mut self) {
        if self.waiting_for_result {
            self.out.push('\n');
            self.waiting_for_result = false;
        }
    }

    pub fn write_header(&mut self, line: &str) {
        self.new_line();
        self.out.push_str(line);
        self.out.push('\n');
    }

    pub fn on_command(&mut self, depth: u32, command: &str) {
        self.new_line();
        self.indent_and_save(depth);
        self.out.push_str("[C] ");
        self.out.push_str(command);
        self.waiting_for_result = true;
    }

    pub fn on_return(&mut self, depth: u32, command: &str, result: i32) {
        use std::fmt::Write;
        if self.waiting_for_result {
            let _ = writeln!(self.out, " -> {result}");
            self.waiting_for_result = false;
        } else {
            self.indent_and_save(depth);
            let _ = writeln!(self.out, "[R = {result}] {command}");
        }
    }

    pub fn on_call(&mut self, depth: u32, function: &str, size: usize) {
        use std::fmt::Write;
        self.new_line();
        self.indent_and_save(depth);
        let _ = writeln!(self.out, "[F] {function} size={size}");
    }

    pub fn on_error(&mut self, message: &str) {
        self.new_line();
        self.indent_and_save(self.last_indent + 1);
        self.out.push_str("[E] ");
        self.out.push_str(message);
    }

    pub fn finish(mut self) -> String {
        self.new_line();
        self.out
    }
}

#[derive(Default)]
pub struct ExecState {
    pub queue: VecDeque<Entry>,
    new_top: Vec<Entry>,
    pub quota: i64,
    pub limit: i64,
    pub fork_limit: i32,
    overflow: bool,
    pub current_depth: u32,
    /// A run loop is active (nested invocations just queue).
    pub active: bool,
    /// Active command tracer (`ExecutionContext.tracer()`, set by `/debug function`).
    pub tracer: Option<Tracer>,
}

impl ExecState {
    pub fn queue_next(&mut self, e: Entry) {
        if self.new_top.len() + self.queue.len() > MAX_QUEUE {
            self.overflow = true;
            self.new_top.clear();
            self.queue.clear();
        }
        if !self.overflow {
            self.new_top.push(e);
        }
    }
    pub fn discard_at_depth_or_higher(&mut self, d: u32) {
        while self.queue.front().is_some_and(|e| e.frame.depth >= d) {
            self.queue.pop_front();
        }
    }
    fn push_new(&mut self) {
        for e in self.new_top.drain(..).rev() {
            self.queue.push_front(e);
        }
    }
    pub fn increment_cost(&mut self) {
        self.quota -= 1;
    }
    /// Frame for a new top-level call (`createTopFrame`).
    pub fn top_frame(&self, ret: Callback) -> Frame {
        if self.current_depth == 0 {
            Frame { depth: 0, ret, control: FrameControl::ClearAll }
        } else {
            let d = self.current_depth + 1;
            Frame { depth: d, ret, control: FrameControl::DiscardFrom(d) }
        }
    }
}

/// `Commands.executeCommandInContext`: run `setup` against the current
/// execution context, creating a top-level one (and running its queue)
/// when none is active.
pub fn in_context(g: &mut Game, setup: impl FnOnce(&mut Game)) {
    static RULE_SEQ_LEN: OnceLock<Option<usize>> = OnceLock::new();
    static RULE_FORK_LIMIT: OnceLock<Option<usize>> = OnceLock::new();
    if g.exec.active {
        setup(g);
        return;
    }
    let chain_limit = rule_int(&g.rules, &RULE_SEQ_LEN, "max_command_sequence_length", 65536).max(1) as i64;
    let fork_limit = rule_int(&g.rules, &RULE_FORK_LIMIT, "max_command_forks", 65536);
    g.exec.active = true;
    g.exec.quota = chain_limit;
    g.exec.limit = chain_limit;
    g.exec.fork_limit = fork_limit;
    g.exec.overflow = false;
    setup(g);
    run_queue(g);
    g.exec.active = false;
    g.exec.queue.clear();
    g.exec.new_top.clear();
    g.exec.current_depth = 0;
}

fn run_queue(g: &mut Game) {
    g.exec.push_new();
    loop {
        if g.exec.quota <= 0 {
            tracing::info!("Command execution stopped due to limit (executed {} commands)", g.exec.limit);
            break;
        }
        let Some(entry) = g.exec.queue.pop_front() else { return };
        g.exec.current_depth = entry.frame.depth;
        run_entry(g, entry);
        if g.exec.overflow {
            tracing::error!("Command execution stopped due to command queue overflow (max {MAX_QUEUE})");
            break;
        }
        g.exec.push_new();
    }
    g.exec.current_depth = 0;
}

/// Queue a parsed command for `source` (`queueInitialCommandExecution`).
pub fn queue_command(g: &mut Game, input: Arc<str>, chain: Arc<Chain>, source: Source, ret: Callback) {
    let frame = g.exec.top_frame(ret);
    if is_direct_exec(g, &chain) {
        g.exec.queue_next(Entry { frame, action: Action::Execute { input, mods: Mods::default(), chain, source } });
        return;
    }
    let sources = vec![source.clone()];
    g.exec.queue_next(Entry { frame, action: Action::Build { input, chain, stage: 0, mods: Mods::default(), original: source, sources } });
}

/// Queue a function call (`queueInitialFunctionCall`).
pub fn queue_function(g: &mut Game, func: Arc<Function>, source: Source, ret: Callback) {
    let frame = g.exec.top_frame(ret);
    let cb = source.callback.clone();
    g.exec.queue_next(Entry { frame, action: Action::Call { func, cb, return_parent: false, source } });
}

fn run_entry(g: &mut Game, e: Entry) {
    let Entry { frame, action } = e;
    match action {
        Action::Build { input, chain, stage, mods, original, sources } => build(g, &frame, input, chain, stage, mods, original, sources),
        Action::Execute { input, mods, chain, source } => execute(g, &input, mods, &chain, source),
        Action::Lines { lines, index, source } => {
            let line = &lines.lines[index];
            let (input, chain) = (line.input.clone(), line.chain.clone());
            let direct = is_direct_exec(g, &chain);
            if index + 1 < lines.lines.len() {
                // self entry first in new_top order: queued after the line
                let me = Entry { frame: frame.clone(), action: Action::Lines { lines: lines.clone(), index: index + 1, source: source.clone() } };
                if direct {
                    g.exec.queue_next(Entry { frame, action: Action::Execute { input, mods: Mods::default(), chain, source } });
                } else {
                    let sources = vec![source.clone()];
                    g.exec.queue_next(Entry {
                        frame,
                        action: Action::Build { input, chain, stage: 0, mods: Mods::default(), original: source, sources },
                    });
                }
                g.exec.queue_next(me);
            } else if direct {
                g.exec.queue_next(Entry { frame, action: Action::Execute { input, mods: Mods::default(), chain, source } });
            } else {
                let sources = vec![source.clone()];
                g.exec.queue_next(Entry {
                    frame,
                    action: Action::Build { input, chain, stage: 0, mods: Mods::default(), original: source, sources },
                });
            }
        }
        Action::ExecEach { input, mods, chain, sources, index } => {
            let src = sources[index].clone();
            g.exec.queue_next(Entry { frame: frame.clone(), action: Action::Execute { input: input.clone(), mods, chain: chain.clone(), source: src } });
            if index + 1 < sources.len() {
                g.exec.queue_next(Entry { frame, action: Action::ExecEach { input, mods, chain, sources, index: index + 1 } });
            }
        }
        Action::Call { func, cb, return_parent, source } => {
            g.exec.increment_cost();
            if let Some(tr) = g.exec.tracer.as_mut() {
                tr.on_call(frame.depth, &func.id, func.lines.len());
            }
            let new_depth = frame.depth + 1;
            let control = if return_parent { frame.control } else { FrameControl::DiscardFrom(new_depth) };
            let nf = Frame { depth: new_depth, ret: cb, control };
            match func.lines.len() {
                0 => {}
                _ => g.exec.queue_next(Entry { frame: nf, action: Action::Lines { lines: func, index: 0, source } }),
            }
        }
        Action::Fallthrough => {
            frame.return_failure(g);
            frame.discard(g);
        }
        Action::Task(f) => f(g, &frame),
    }
}

/// `BuildContexts.execute`.
#[allow(clippy::too_many_arguments)]
fn build(g: &mut Game, frame: &Frame, input: Arc<str>, chain: Arc<Chain>, mut stage: usize, mut mods: Mods, original: Source, mut sources: Vec<Source>) {
    // Vanilla `BuildContexts.TopLevel` / `BuildContexts.Unbound` trace at command start (stage == 0),
    // whereas `BuildContexts.Continuation` (stage > 0) does not re-emit `[C]`.
    if stage == 0 {
        if let Some(tr) = g.exec.tracer.as_mut() {
            tr.on_command(frame.depth, &input);
        }
    }
    let fork_limit = g.exec.fork_limit;
    while stage < chain.modifiers.len() {
        let ctx = &chain.modifiers[stage];
        let Some(node) = ctx.last else { return };
        if g.cmds.tree.node(node).redirect.is_some() && g.cmds.is_forking(node) {
            mods = mods.set_forked();
        }
        match g.cmds.modifier_of(node) {
            Some(Modifier::Custom { f, .. }) => {
                f(g, original, sources, chain.clone(), stage, mods, frame.clone());
                return;
            }
            Some(Modifier::Simple { f, .. }) => {
                g.exec.increment_cost();
                let forked = mods.forked();
                let mut next: Vec<Source> = Vec::new();
                for src in &sources {
                    let r = {
                        let mut c = super::Ctx { g, src, c: ctx, chain: &chain, stage };
                        f(&mut c)
                    };
                    match r {
                        Ok(new) => {
                            if next.len() + new.len() >= fork_limit as usize {
                                handle_error(
                                    g,
                                    &original,
                                    &CmdError::new(Text::tr("command.forkLimit", vec![Text::plain(fork_limit.to_string())])),
                                    forked,
                                );
                                return;
                            }
                            next.extend(new);
                        }
                        Err(e) => {
                            // runModifier: forked mode swallows the error (empty
                            // result); BuildContexts passes a no-op consumer
                            if forked {
                                continue;
                            }
                            handle_error(g, src, &e, false);
                            return;
                        }
                    }
                }
                sources = next;
            }
            None => {}
        }
        stage += 1;
    }
    if sources.is_empty() {
        if mods.is_return() {
            g.exec.queue_next(Entry { frame: frame.clone(), action: Action::Fallthrough });
        }
        return;
    }
    let exe = &chain.executable;
    let Some(node) = exe.command else { return };
    match g.cmds.executor(node) {
        Some(Executor::Custom(f)) => {
            for s in sources {
                f(g, s, chain.clone(), mods, frame.clone());
            }
        }
        _ => {
            if mods.is_return() {
                let mut first = sources.swap_remove(0);
                first.callback = chain_cb(&first.callback, &frame.ret);
                sources = vec![first];
            }
            match sources.len() {
                1 => {
                    if let Some(s) = sources.pop() {
                        g.exec.queue_next(Entry { frame: frame.clone(), action: Action::Execute { input, mods, chain, source: s } });
                    }
                }
                2 => {
                    if let (Some(b), Some(a)) = (sources.pop(), sources.pop()) {
                        g.exec.queue_next(Entry { frame: frame.clone(), action: Action::Execute { input: input.clone(), mods, chain: chain.clone(), source: a } });
                        g.exec.queue_next(Entry { frame: frame.clone(), action: Action::Execute { input, mods, chain, source: b } });
                    }
                }
                _ => {
                    g.exec.queue_next(Entry {
                        frame: frame.clone(),
                        action: Action::ExecEach { input, mods, chain, sources: Arc::new(sources), index: 0 },
                    });
                }
            }
        }
    }
}

/// `ExecuteCommand.execute` + `ContextChain.runExecutable`.
fn execute(g: &mut Game, input: &str, mods: Mods, chain: &Arc<Chain>, source: Source) {
    g.exec.increment_cost();
    let depth = g.exec.current_depth;
    let exe = &chain.executable;
    let Some(node) = exe.command else { return };
    let Some(Executor::Simple(f)) = g.cmds.executor(node) else {
        let e = super::unimplemented_error(g, node);
        call_cb(g, &source.callback, false, 0);
        if !mods.forked() {
            handle_error(g, &source, &e, false);
        }
        return;
    };
    let r = {
        let n = chain.modifiers.len();
        let mut c = super::Ctx { g, src: &source, c: exe, chain, stage: n };
        f(&mut c)
    };
    match r {
        Ok(v) => {
            if let Some(tr) = g.exec.tracer.as_mut() {
                tr.on_return(depth, input, v);
            }
            call_cb(g, &source.callback, true, v);
        }
        Err(e) => {
            call_cb(g, &source.callback, false, 0);
            if !mods.forked() {
                handle_error(g, &source, &e, false);
            }
        }
    }
}

/// `ExecutionCommandSource.handleError`.
pub fn handle_error(g: &mut Game, src: &Source, e: &CmdError, forked: bool) {
    if !forked {
        if let Some(tr) = g.exec.tracer.as_mut() {
            tr.on_error(&e.msg.plain_string());
        }
        super::feedback::send_failure(g, src, &e.msg);
    }
}
