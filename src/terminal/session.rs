use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io::{self, Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use portable_pty::{CommandBuilder, PtySize};
use schemars::JsonSchema;
use serde::Serialize;
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

use super::{
    Error, Shell,
    command::{CommandState, Decoder, Event, Marker},
    output::{Format, History, Output, ReadMode},
    platform::Platform,
};

const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(if cfg!(target_os = "macos") { 8 } else { 2 });
const REAP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, clap::Args)]
pub(crate) struct Settings {
    /// Maximum simultaneous sessions, including sessions still cleaning up.
    #[arg(long, env = "CONTINUUM_MAX_SESSIONS", default_value_t = 16, value_parser = clap::value_parser!(u32).range(1..=64))]
    pub max_sessions: u32,
    /// Retained bytes per session, per history representation.
    #[arg(long, env = "CONTINUUM_HISTORY_BYTES", default_value_t = 1_048_576, value_parser = clap::value_parser!(u32).range(4096..=8_388_608))]
    pub history_bytes: u32,
    /// Aggregate session buffer and screen reservation in MiB.
    #[arg(long, env = "CONTINUUM_MEMORY_MIB", default_value_t = 64, value_parser = clap::value_parser!(u32).range(1..=1024))]
    pub memory_mib: u32,
    /// Maximum accepted command or input bytes before encoding.
    #[arg(long, env = "CONTINUUM_INPUT_BYTES", default_value_t = 65_536, value_parser = clap::value_parser!(u32).range(1..=65_536))]
    pub input_bytes: u32,
    /// Maximum requested tool wait in milliseconds.
    #[arg(long, env = "CONTINUUM_WAIT_MS", default_value_t = 30_000, value_parser = clap::value_parser!(u32).range(0..=30_000))]
    pub wait_ms: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Lifecycle {
    Starting,
    Active,
    Closing,
    Closed,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Id(Uuid);

impl Id {
    fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub(crate) fn parse(text: &str) -> Result<Self, Error> {
        text.strip_prefix("term_")
            .filter(|text| text.len() == 32)
            .and_then(|text| Uuid::parse_str(text).ok())
            .map(Self)
            .ok_or_else(|| {
                Error::Invalid(
                    "invalid terminal ID; use the ID returned by terminal_create or terminal_check"
                        .into(),
                )
            })
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "term_{}", self.0.simple())
    }
}

pub(crate) struct Create {
    pub name: Option<String>,
    pub shell: Shell,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub rows: u16,
    pub cols: u16,
}

#[derive(Clone, Serialize, JsonSchema)]
pub(crate) struct Metadata {
    pub id: String,
    name: Option<String>,
    state: Lifecycle,
    shell: Shell,
    cwd: String,
    cols: u16,
    rows: u16,
    created_at_ms: u64,
    last_activity_ms: u64,
    command_state: CommandState,
    command_id: Option<Uuid>,
    exit_code: Option<i32>,
    shell_exit_code: Option<u32>,
    failure: Option<&'static str>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Created {
    #[serde(flatten)]
    pub session: Metadata,
    pub output_cursor: &'static str,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Snapshot {
    #[serde(flatten)]
    session: Metadata,
    #[serde(flatten)]
    pub output: Output,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Executed {
    accepted: bool,
    active: bool,
    submitted_command_id: Option<Uuid>,
    #[serde(flatten)]
    pub snapshot: Snapshot,
}

#[derive(Clone, Copy, Serialize, JsonSchema)]
pub(crate) struct Cleanup {
    shell_reaped: bool,
    process_tree: &'static str,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Closed {
    pub id: String,
    already_closed: bool,
    #[serde(flatten)]
    cleanup: Cleanup,
}

pub(crate) struct Query {
    pub mode: ReadMode,
    pub format: Format,
    pub cursor: u64,
    pub max: usize,
    pub wait: Duration,
}

pub(crate) enum SendInput {
    Command { text: String, assume_ready: bool },
    Input { text: String, enter: bool },
    Key(u8),
}

struct Registry {
    sessions: HashMap<Uuid, Arc<Session>>,
    closed: VecDeque<(Id, Cleanup)>,
    accepting: bool,
}

pub(crate) struct Manager {
    registry: Mutex<Registry>,
    pub settings: Settings,
}

impl Manager {
    pub(crate) fn new(settings: Settings) -> Self {
        Self {
            registry: Mutex::new(Registry {
                sessions: HashMap::new(),
                closed: VecDeque::new(),
                accepting: true,
            }),
            settings,
        }
    }

    pub(crate) fn wait(&self, ms: u32) -> Result<Duration, Error> {
        if ms > self.settings.wait_ms {
            return Err(Error::Invalid(format!(
                "wait_ms must be at most {}",
                self.settings.wait_ms
            )));
        }
        Ok(Duration::from_millis(u64::from(ms)))
    }

    pub(crate) async fn create(&self, request: Create) -> Result<Created, Error> {
        validate(&request)?;
        let (shell, path) = request.shell.resolve()?;
        let cwd = request
            .cwd
            .map_or_else(std::env::current_dir, Ok)
            .map_err(|_| {
                Error::Invalid("could not determine the current working directory".into())
            })?;
        if !cwd.is_dir() {
            return Err(Error::Invalid(
                "cwd must identify an existing directory".into(),
            ));
        }
        let cwd =
            std::path::absolute(cwd).map_err(|_| Error::Invalid("could not resolve cwd".into()))?;
        let id = Id::new();
        let now = now_ms();
        let size = PtySize {
            rows: request.rows,
            cols: request.cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let capacity = self.settings.history_bytes as usize;
        // Two histories, two grids with allocator headroom, decoder scratch and
        // the largest single encoded input. Stack and OS allocations are separate.
        let reservation =
            2 * capacity + usize::from(size.rows) * usize::from(size.cols) * 144 + 512 * 1024;
        let (sender, messages) = mpsc::sync_channel(1);
        let session = Arc::new(Session {
            info: Metadata {
                id: id.to_string(),
                name: request.name,
                state: Lifecycle::Starting,
                shell,
                cwd: cwd.display().to_string(),
                rows: size.rows,
                cols: size.cols,
                created_at_ms: now,
                last_activity_ms: now,
                command_state: CommandState::Unknown,
                command_id: None,
                exit_code: None,
                shell_exit_code: None,
                failure: None,
            },
            marker: Marker::new(),
            reservation,
            updates: watch::Sender::new(0),
            shared: Mutex::new(State {
                history: None,
                phase: Lifecycle::Starting,
                activity: now,
                command_state: CommandState::Unknown,
                command_id: None,
                exit_code: None,
                shell_exit_code: None,
                failure: None,
                initialized: false,
                ready_seen: false,
                pending: false,
                sender: Some(sender),
                close: None,
                cleanup: None,
            }),
        });
        let command = shell.builder(&path, &cwd, request.env, &session.marker);
        {
            let mut reg = lock(&self.registry);
            if !reg.accepting {
                return Err(Error::Inactive);
            }
            let budget = self.settings.memory_mib as usize * 1024 * 1024;
            while reg.sessions.len() >= self.settings.max_sessions as usize
                || reg.sessions.values().map(|s| s.reservation).sum::<usize>() + reservation
                    > budget
            {
                let retired = reg
                    .sessions
                    .iter()
                    .filter_map(|(&id, s)| {
                        let state = lock(&s.shared);
                        state.cleanup.map(|cleanup| (id, state.activity, cleanup))
                    })
                    .min_by_key(|&(_, activity, _)| activity);
                let Some((old, _, cleanup)) = retired else {
                    return Err(Error::Capacity);
                };
                retire(&mut reg, Id(old), cleanup);
            }
            reg.sessions.insert(id.0, Arc::clone(&session));
        }
        let worker = Arc::clone(&session);
        if thread::Builder::new()
            .name("continuum-session".into())
            .spawn(move || {
                worker.supervise(command, size, capacity, messages);
            })
            .is_err()
        {
            session.fail("could not start the terminal supervisor");
        }
        let mut changes = session.updates.subscribe();
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            while lock(&session.shared).phase == Lifecycle::Starting {
                if changes.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
        let info = session.metadata(&lock(&session.shared));
        if let Some(failure) = info.failure {
            return Err(Error::Backend(failure.into()));
        }
        Ok(Created {
            session: info,
            output_cursor: "0",
        })
    }

    pub(crate) fn list(&self) -> Vec<Metadata> {
        let mut list: Vec<_> = lock(&self.registry)
            .sessions
            .values()
            .filter_map(|session| {
                let state = lock(&session.shared);
                state.cleanup.is_none().then(|| session.metadata(&state))
            })
            .collect();
        list.sort_unstable_by_key(|info| (info.created_at_ms, info.id.clone()));
        list
    }

    fn get(&self, id: Id) -> Result<Arc<Session>, Error> {
        lock(&self.registry)
            .sessions
            .get(&id.0)
            .cloned()
            .ok_or(Error::NotFound)
    }

    pub(crate) async fn check(&self, id: Id, query: Query) -> Result<Snapshot, Error> {
        self.get(id)?.check(query).await
    }

    pub(crate) async fn execute(
        &self,
        id: Id,
        input: SendInput,
        mut query: Query,
    ) -> Result<Executed, Error> {
        let session = self.get(id)?;
        let Submission {
            receipt,
            cursor,
            command_id,
        } = session.send(input, query.format)?;
        match tokio::time::timeout(WRITE_TIMEOUT, receipt).await {
            Ok(Ok(result)) => result?,
            _ => return Err(Error::Uncertain),
        }
        query.cursor = cursor;
        if let Some(command_id) = command_id {
            session.wait_command(command_id, query.wait).await;
            query.wait = Duration::ZERO;
        }
        let snapshot = session.check(query).await?;
        Ok(Executed {
            accepted: true,
            active: snapshot.session.state == Lifecycle::Active,
            submitted_command_id: command_id,
            snapshot,
        })
    }

    pub(crate) async fn close(&self, id: Id, force: bool) -> Result<Closed, Error> {
        let session = {
            let reg = lock(&self.registry);
            if let Some((_, cleanup)) = reg.closed.iter().find(|(closed, _)| *closed == id) {
                return Ok(Closed {
                    id: id.to_string(),
                    already_closed: true,
                    cleanup: *cleanup,
                });
            }
            reg.sessions.get(&id.0).cloned().ok_or(Error::NotFound)?
        };
        let already_closed = session.request_close(force);
        let cleanup = tokio::time::timeout(CLOSE_TIMEOUT, session.wait_closed())
            .await
            .map_err(|_| {
                Error::Backend(
                    "cleanup is still pending; check the terminal or close it again".into(),
                )
            })?;
        retire(&mut lock(&self.registry), id, cleanup);
        Ok(Closed {
            id: id.to_string(),
            cleanup,
            already_closed,
        })
    }

    pub(crate) async fn close_id(&self, id: &str, force: bool) -> Result<Closed, Error> {
        self.close(Id::parse(id)?, force).await
    }

    pub(crate) async fn shutdown(&self) {
        let sessions: Vec<_> = {
            let mut reg = lock(&self.registry);
            reg.accepting = false;
            reg.sessions.values().cloned().collect()
        };
        for session in &sessions {
            session.request_close(true);
        }
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, async {
            for session in sessions {
                session.wait_closed().await;
            }
        })
        .await;
    }
}

fn retire(reg: &mut Registry, id: Id, cleanup: Cleanup) {
    if reg.sessions.remove(&id.0).is_some() {
        if reg.closed.len() == 128 {
            reg.closed.pop_front();
        }
        reg.closed.push_back((id, cleanup));
    }
}

fn validate(request: &Create) -> Result<(), Error> {
    if !(2..=100).contains(&request.rows) || !(10..=240).contains(&request.cols) {
        return Err(Error::Invalid(
            "rows must be 2..=100 and cols must be 10..=240".into(),
        ));
    }
    if request
        .name
        .as_ref()
        .is_some_and(|name| name.len() > 128 || name.chars().any(char::is_control))
    {
        return Err(Error::Invalid(
            "name must be at most 128 bytes and contain no control characters".into(),
        ));
    }
    if request.env.len() > 64
        || request.env.iter().any(|(key, value)| {
            key.is_empty()
                || key.len() > 128
                || key.contains(['=', '\0'])
                || value.len() > 4096
                || value.contains('\0')
        })
        || request
            .env
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum::<usize>()
            > 16_384
    {
        return Err(Error::Invalid(
            "env must contain valid keys and values totaling at most 16384 bytes".into(),
        ));
    }
    Ok(())
}

struct Input {
    bytes: Vec<u8>,
    receipt: Option<oneshot::Sender<Result<(), Error>>>,
    command: Option<Uuid>,
}

struct Submission {
    receipt: oneshot::Receiver<Result<(), Error>>,
    cursor: u64,
    command_id: Option<Uuid>,
}

#[derive(Clone, Copy)]
struct CloseRequest {
    force: bool,
    idle: bool,
}

struct State {
    history: Option<History>,
    phase: Lifecycle,
    activity: u64,
    command_state: CommandState,
    command_id: Option<Uuid>,
    exit_code: Option<i32>,
    shell_exit_code: Option<u32>,
    failure: Option<&'static str>,
    initialized: bool,
    ready_seen: bool,
    pending: bool,
    sender: Option<mpsc::SyncSender<Input>>,
    close: Option<CloseRequest>,
    cleanup: Option<Cleanup>,
}

struct Session {
    info: Metadata,
    marker: Marker,
    reservation: usize,
    updates: watch::Sender<u64>,
    shared: Mutex<State>,
}

impl Session {
    fn metadata(&self, state: &State) -> Metadata {
        Metadata {
            state: state.phase,
            last_activity_ms: state.activity,
            command_state: state.command_state,
            command_id: state.command_id,
            exit_code: state.exit_code,
            shell_exit_code: state.shell_exit_code,
            failure: state.failure,
            ..self.info.clone()
        }
    }

    fn notify(&self) {
        self.updates
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    fn fail(&self, reason: &'static str) {
        let mut state = lock(&self.shared);
        state.phase = Lifecycle::Failed;
        state.failure = Some(reason);
        state.sender.take();
        state.cleanup = Some(Cleanup {
            shell_reaped: false,
            process_tree: "unverified",
        });
        drop(state);
        self.notify();
    }

    fn send(&self, input: SendInput, format: Format) -> Result<Submission, Error> {
        let mut state = lock(&self.shared);
        if state.phase != Lifecycle::Active {
            return Err(Error::Inactive);
        }
        if state.pending {
            return Err(Error::Busy);
        }
        let (bytes, command, next) = match input {
            SendInput::Command { text, assume_ready } => {
                match state.command_state {
                    CommandState::Running | CommandState::Submitted => return Err(Error::Busy),
                    CommandState::Unknown if !assume_ready => return Err(Error::Unknown),
                    _ => {}
                }
                let id = Uuid::new_v4();
                (
                    self.info.shell.encode(&text, id, &self.marker)?,
                    Some(id),
                    CommandState::Submitted,
                )
            }
            SendInput::Input { text, enter } => {
                let mut bytes = text.into_bytes();
                if enter {
                    bytes.push(b'\r');
                }
                (bytes, None, self.input_state(&state, false))
            }
            SendInput::Key(byte) => (vec![byte], None, self.input_state(&state, byte == 3)),
        };
        let cursor = state
            .history
            .as_ref()
            .map_or(0, |history| history.cursor(format));
        let (receipt, result) = oneshot::channel();
        let sender = state.sender.as_ref().ok_or(Error::Inactive)?;
        sender
            .try_send(Input {
                bytes,
                receipt: Some(receipt),
                command,
            })
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => Error::Busy,
                mpsc::TrySendError::Disconnected(_) => Error::Inactive,
            })?;
        state.pending = true;
        state.activity = now_ms();
        if let Some(id) = command {
            state.command_id = Some(id);
            state.exit_code = None;
        }
        if next == CommandState::Unknown {
            state.exit_code = None;
        }
        state.command_state = next;
        drop(state);
        self.notify();
        Ok(Submission {
            receipt: result,
            cursor,
            command_id: command,
        })
    }

    fn input_state(&self, state: &State, interrupt: bool) -> CommandState {
        match state.command_state {
            CommandState::Running | CommandState::Submitted if !interrupt => state.command_state,
            _ => CommandState::Unknown,
        }
    }

    async fn wait_command(&self, id: Uuid, wait: Duration) {
        let mut changes = self.updates.subscribe();
        let _ = tokio::time::timeout(wait, async {
            loop {
                {
                    let state = lock(&self.shared);
                    if state.phase != Lifecycle::Active
                        || state.command_id != Some(id)
                        || !matches!(
                            state.command_state,
                            CommandState::Submitted | CommandState::Running
                        )
                    {
                        break;
                    }
                }
                if changes.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
    }

    async fn check(&self, query: Query) -> Result<Snapshot, Error> {
        let mut changes = self.updates.subscribe();
        let deadline = tokio::time::Instant::now() + query.wait;
        loop {
            {
                let state = lock(&self.shared);
                let output = match &state.history {
                    Some(history) => {
                        history.read(query.format, query.mode, query.cursor, query.max)?
                    }
                    None if query.cursor == 0 => Output::empty(query.format, query.mode),
                    None => {
                        return Err(Error::Invalid(
                            "cursor is ahead of this output stream".into(),
                        ));
                    }
                };
                if query.mode != ReadMode::Delta
                    || !output.output.is_empty()
                    || output.history_gap
                    || matches!(
                        state.phase,
                        Lifecycle::Failed | Lifecycle::Closed | Lifecycle::Closing
                    )
                    || tokio::time::Instant::now() >= deadline
                {
                    return Ok(Snapshot {
                        session: self.metadata(&state),
                        output,
                    });
                }
            }
            let _ = tokio::time::timeout_at(deadline, changes.changed()).await;
        }
    }

    fn request_close(&self, force: bool) -> bool {
        let mut state = lock(&self.shared);
        if state.cleanup.is_some() {
            return true;
        }
        let idle = !state.pending
            && matches!(
                state.command_state,
                CommandState::Idle | CommandState::Completed
            );
        let request = state.close.get_or_insert(CloseRequest { force, idle });
        request.force |= force;
        state.phase = Lifecycle::Closing;
        drop(state);
        self.notify();
        false
    }

    async fn wait_closed(&self) -> Cleanup {
        let mut changes = self.updates.subscribe();
        loop {
            if let Some(cleanup) = lock(&self.shared).cleanup {
                return cleanup;
            }
            let _ = changes.changed().await;
        }
    }

    fn supervise(
        self: &Arc<Self>,
        command: CommandBuilder,
        size: PtySize,
        capacity: usize,
        messages: mpsc::Receiver<Input>,
    ) {
        let Ok(platform) = Platform::new() else {
            self.fail("could not initialize PTY cleanup resources");
            return;
        };
        let Ok(pair) = portable_pty::native_pty_system().openpty(size) else {
            self.fail("could not open a platform PTY");
            return;
        };
        let Ok((reader, writer)) = platform.streams(pair.master.as_ref()) else {
            self.fail("could not open PTY input and output streams");
            return;
        };
        let mut history = History::new(capacity, size.rows, size.cols);
        if self.info.shell.powershell() {
            // PowerShell's console input can query the terminal cursor.
            history.enable_cursor_reports();
        }
        lock(&self.shared).history = Some(history);
        let read_session = Arc::clone(self);
        let Ok(reader) = thread::Builder::new()
            .name("continuum-reader".into())
            .spawn(move || read_session.read_loop(reader))
        else {
            self.fail("could not start the PTY reader");
            return;
        };
        let child = pair.slave.spawn_command(command);
        drop(pair.slave);
        let Ok(mut child) = child else {
            platform.drain_and_release(pair.master, &reader);
            let _ = reader.join();
            self.fail("could not start the selected shell");
            return;
        };
        let attached = platform.attach(child.as_ref()).is_ok();
        let write_session = Arc::clone(self);
        let writer = thread::Builder::new()
            .name("continuum-writer".into())
            .spawn(move || write_session.write_loop(writer, messages));
        let child_status = if attached && writer.is_ok() {
            {
                let mut state = lock(&self.shared);
                state.initialized = true;
                self.activate_if_ready(&mut state);
            }
            self.notify();
            let mut bytes = Vec::new();
            // portable-pty opts in to inheriting a cursor on Windows. This PTY
            // starts with a blank screen at row 1, column 1.
            if cfg!(windows) {
                bytes.extend_from_slice(b"\x1b[1;1R");
            }
            bytes.extend(
                self.info
                    .shell
                    .bootstrap(&self.marker)
                    .into_iter()
                    .flatten(),
            );
            if !bytes.is_empty()
                && let Some(sender) = &lock(&self.shared).sender
            {
                let _ = sender.try_send(Input {
                    bytes,
                    receipt: None,
                    command: None,
                });
            }
            self.monitor(&platform, pair.master.as_ref(), child.as_mut())
        } else {
            let _ = child.kill();
            self.reap(&platform, child.as_mut())
        };
        {
            let mut state = lock(&self.shared);
            state.phase = Lifecycle::Closing;
            state.sender.take();
        }
        self.notify();
        let process_tree = if attached {
            platform.verify_tree()
        } else {
            "unverified"
        };
        platform.drain_and_release(pair.master, &reader);
        let reader_ok = reader.join().is_ok();
        let writer_ok = writer.is_ok_and(|worker| worker.join().is_ok());
        let mut state = lock(&self.shared);
        state.shell_exit_code = child_status.map(|status| status.exit_code());
        if !attached
            || !reader_ok
            || !writer_ok
            || state.shell_exit_code.is_none()
            || state.failure.is_some()
        {
            state.phase = Lifecycle::Failed;
            if state.failure.is_none() {
                state.failure =
                    Some("PTY cleanup or worker initialization could not be fully verified");
            }
        } else {
            state.phase = Lifecycle::Closed;
        }
        if matches!(
            state.command_state,
            CommandState::Running | CommandState::Submitted
        ) {
            state.command_state = CommandState::Unknown;
        }
        state.cleanup = Some(Cleanup {
            shell_reaped: state.shell_exit_code.is_some(),
            process_tree,
        });
        state.activity = now_ms();
        drop(state);
        self.notify();
    }

    fn monitor(
        &self,
        platform: &Platform,
        master: &dyn portable_pty::MasterPty,
        child: &mut dyn portable_pty::Child,
    ) -> Option<portable_pty::ExitStatus> {
        loop {
            let closing = lock(&self.shared).close;
            if let Some(close) = closing {
                if !close.force {
                    if cfg!(windows)
                        && close.idle
                        && let Some(sender) = &lock(&self.shared).sender
                    {
                        let _ = sender.try_send(Input {
                            bytes: b"exit\r".to_vec(),
                            receipt: None,
                            command: None,
                        });
                    }
                    if let Err(error) = platform.signal(master, child, false) {
                        tracing::warn!(%error, "graceful terminal termination failed");
                    }
                    let until = Instant::now() + Duration::from_millis(350);
                    while Instant::now() < until
                        && !lock(&self.shared)
                            .close
                            .is_some_and(|request| request.force)
                    {
                        thread::park_timeout(Duration::from_millis(25));
                    }
                }
                // On Unix the leader remains unreaped through escalation, so
                // its numeric process group cannot be recycled in this window.
                if let Err(error) = platform.signal(master, child, true) {
                    tracing::warn!(%error, "terminal escalation failed");
                }
                return self.reap(platform, child);
            }
            match platform.try_wait(child) {
                Ok(Some(status)) => return Some(status),
                Ok(None) => thread::park_timeout(Duration::from_millis(50)),
                Err(error) => {
                    tracing::warn!(%error, "error polling PTY shell");
                    let _ = platform.signal(master, child, true);
                    return self.reap(platform, child);
                }
            }
        }
    }

    fn reap(
        &self,
        platform: &Platform,
        child: &mut dyn portable_pty::Child,
    ) -> Option<portable_pty::ExitStatus> {
        let deadline = Instant::now() + REAP_TIMEOUT;
        while Instant::now() < deadline {
            match platform.try_wait(child) {
                Ok(Some(status)) => return Some(status),
                Ok(None) => thread::park_timeout(Duration::from_millis(20)),
                Err(error) => {
                    tracing::warn!(%error, "could not reap PTY shell");
                    break;
                }
            }
        }
        None
    }

    fn read_loop(&self, mut reader: Box<dyn Read + Send>) {
        let mut decoder = Decoder::new(&self.marker, self.info.cols);
        let mut buffer = [0; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    let bytes = &buffer[..count];
                    let (text, events) = decoder.push(bytes);
                    {
                        let mut state = lock(&self.shared);
                        let report_positions = cfg!(unix) || state.phase == Lifecycle::Active;
                        if let Some(history) = &mut state.history {
                            history.push_raw(bytes);
                            history.push_text(text);
                            let reports = history.take_cursor_reports();
                            if report_positions
                                && !reports.is_empty()
                                && let Some(sender) = &state.sender
                            {
                                let _ = sender.try_send(Input {
                                    bytes: reports,
                                    receipt: None,
                                    command: None,
                                });
                            }
                        }
                        state.activity = now_ms();
                        for event in events {
                            self.event(&mut state, *event);
                        }
                    }
                    self.notify();
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    // Windows reports a closed ConPTY pipe as EOF or broken pipe.
                    if !matches!(
                        error.kind(),
                        io::ErrorKind::BrokenPipe | io::ErrorKind::UnexpectedEof
                    ) {
                        let mut state = lock(&self.shared);
                        state.failure = Some("PTY output stream stopped unexpectedly");
                        state.phase = Lifecycle::Closing;
                        state.close = Some(CloseRequest {
                            force: true,
                            idle: false,
                        });
                    }
                    break;
                }
            }
        }
        {
            let mut state = lock(&self.shared);
            if let Some(history) = &mut state.history {
                history.push_text(decoder.finish());
                history.finish();
            }
        }
        self.notify();
    }

    fn event(&self, state: &mut State, event: Event) {
        match event {
            Event::Ready | Event::Prompt if state.phase == Lifecycle::Starting => {
                state.ready_seen = true;
                self.activate_if_ready(state);
            }
            Event::Prompt if self.info.shell == Shell::Cmd && state.phase == Lifecycle::Active => {
                state.command_state = if matches!(
                    state.command_state,
                    CommandState::Submitted | CommandState::Running
                ) {
                    CommandState::Completed
                } else {
                    CommandState::Idle
                };
            }
            Event::Start(id)
                if state.command_id == Some(id)
                    && state.command_state == CommandState::Submitted =>
            {
                state.command_state = CommandState::Running;
            }
            Event::Done(id, code) if state.command_id == Some(id) => {
                state.command_state = CommandState::Completed;
                state.exit_code = code;
            }
            _ => {}
        }
    }

    fn activate_if_ready(&self, state: &mut State) {
        if state.initialized && state.ready_seen && state.phase == Lifecycle::Starting {
            state.phase = Lifecycle::Active;
            state.command_state = CommandState::Idle;
        }
    }

    fn write_loop(&self, mut writer: Box<dyn Write + Send>, messages: mpsc::Receiver<Input>) {
        for input in messages {
            let rejected = input.receipt.is_some() && lock(&self.shared).phase != Lifecycle::Active;
            let result = if rejected {
                Err(Error::Inactive)
            } else {
                write_input(writer.as_mut(), &input.bytes).map_err(|_| Error::Uncertain)
            };
            if let Some(receipt) = input.receipt {
                let mut state = lock(&self.shared);
                state.pending = false;
                if result.is_err()
                    && state.command_state == CommandState::Submitted
                    && state.command_id == input.command
                {
                    state.command_state = CommandState::Unknown;
                }
                drop(state);
                let _ = receipt.send(result);
            } else if result.is_err() {
                let mut state = lock(&self.shared);
                if state.phase == Lifecycle::Starting {
                    state.failure = Some("could not initialize the interactive shell");
                    state.close = Some(CloseRequest {
                        force: true,
                        idle: false,
                    });
                }
            }
            self.notify();
        }
    }
}

fn write_input(writer: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        // Darwin's tty input queue can drop characters from large bursts while
        // Bash redraws a multiline command. Give the reader time between chunks.
        for (index, chunk) in bytes.chunks(128).enumerate() {
            if index != 0 {
                thread::sleep(Duration::from_millis(2));
            }
            writer.write_all(chunk)?;
        }
    } else {
        writer.write_all(bytes)?;
    }
    writer.flush()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or_default()
}
