//! One connection, and the streams sharing it.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use fjord_schema::{
    id::FactId,
    schema::{LocalInterner, PredicateId, Schema},
};
use fjord_wire::{
    Control, ControlOp, ControlReply, FrameHeader, FrameKind, Mode, Startup, StreamId, WireFact,
    decode_desc, encode_block, encode_frame, frame,
    protocol::{self, kinds},
};

use crate::{error::ClientError, rows::Rows};

/// What the server said when the session opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hello {
    pub version: u32,
    pub schema_fingerprint: u64,
    pub predicates: u64,
}

/// What a write stream did.
///
/// `created` counts **every** fact written, nested targets included, and `deduped`
/// those already there. A producer sending a thousand declarations that all name one
/// file sees a thousand and one created and nine hundred and ninety-nine deduped —
/// which is how it can tell interning is working without querying anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Written {
    pub created: u64,
    pub deduped: u64,
}

impl Written {
    /// Facts touched, however they resolved.
    #[must_use]
    pub fn seen(&self) -> u64 {
        self.created + self.deduped
    }
}

/// What sealing a database came to.
///
/// The client's own type rather than `fjord-store`'s: a client does not depend on
/// a storage engine to be told what a fingerprint is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sealed {
    pub fingerprint: u64,
    pub facts: u64,
    pub bytes: u64,
    /// It was already Complete, so nothing was done. A re-run after a crash cannot
    /// tell whether it is the re-run or the original, and both must succeed.
    pub already_complete: bool,
}

/// The socket underneath, whichever kind it is.
///
/// **One enum rather than a generic parameter**, and that is a deliberate trade: making
/// [`Connection`] generic over `Read + Write` would put a type parameter into every
/// signature that touches it — `Rows`, the CLI's command functions, the shell's `Repl` —
/// to express a choice made once, at connect, and never again. The dispatch it costs is
/// one branch per frame, against a syscall.
enum Transport {
    Unix(UnixStream),
    Tcp(std::net::TcpStream),
}

impl Transport {
    fn shutdown(&self) -> std::io::Result<()> {
        match self {
            Transport::Unix(socket) => socket.shutdown(Shutdown::Both),
            Transport::Tcp(socket) => socket.shutdown(Shutdown::Both),
        }
    }
}

impl Read for &Transport {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Transport::Unix(socket) => (&*socket).read(buffer),
            Transport::Tcp(socket) => (&*socket).read(buffer),
        }
    }
}

impl Write for &Transport {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        match self {
            Transport::Unix(socket) => (&*socket).write(buffer),
            Transport::Tcp(socket) => (&*socket).write(buffer),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Transport::Unix(socket) => (&*socket).flush(),
            Transport::Tcp(socket) => (&*socket).flush(),
        }
    }
}

/// The socket, and whether an [`Interrupter`] has ended it.
///
/// Shared so that an interrupter reaches the socket the connection is blocked on
/// without owning a second descriptor for it.
struct Link {
    transport: Transport,
    /// Shutting the socket down does not discard what the kernel already buffered, so
    /// without this a connection interrupted between two reads would go on to answer
    /// from the buffer — an interrupt that sometimes works.
    interrupted: AtomicBool,
}

/// **A socket the caller made**, for [`Connection::over`].
///
/// Made from a connected [`UnixStream`] or [`TcpStream`](std::net::TcpStream) with
/// `from`, after the program has configured it however it likes — a read timeout, a
/// bounded connect, keepalive. The client changes none of that and adds nothing to it.
///
/// Naming it before handing it over is only needed for one thing: taking an
/// [`interrupter`](Socket::interrupter) **before** the handshake, which is the only way
/// to hold one for a connection that does not exist yet.
pub struct Socket {
    link: Arc<Link>,
}

impl Socket {
    /// A handle that ends whatever connection is made over this socket, the handshake
    /// that makes it included.
    #[must_use]
    pub fn interrupter(&self) -> Interrupter {
        Interrupter {
            link: Arc::downgrade(&self.link),
        }
    }

    fn new(transport: Transport) -> Socket {
        Socket {
            link: Arc::new(Link {
                transport,
                interrupted: AtomicBool::new(false),
            }),
        }
    }
}

impl From<UnixStream> for Socket {
    fn from(stream: UnixStream) -> Socket {
        Socket::new(Transport::Unix(stream))
    }
}

impl From<std::net::TcpStream> for Socket {
    fn from(stream: std::net::TcpStream) -> Socket {
        Socket::new(Transport::Tcp(stream))
    }
}

impl std::fmt::Debug for Socket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Socket").finish_non_exhaustive()
    }
}

/// **A way to end a connection from another thread.**
///
/// Made by [`Socket::interrupter`] or [`Connection::interrupter`], which are the same
/// handle taken before and after the handshake. The client has no timeouts of its own,
/// so a program that wants a deadline keeps this, runs its own clock, and calls
/// [`interrupt`](Interrupter::interrupt) when the wait has been long enough.
///
/// It is not [`Connection::cancel`], which is in band, ends one result and leaves the
/// connection working. This is out of band and ends the connection.
///
/// It does not keep the socket open: once the connection is dropped, the handle is
/// inert.
#[derive(Clone)]
pub struct Interrupter {
    link: Weak<Link>,
}

impl Interrupter {
    /// Shut the connection down, waking a call blocked reading from it.
    ///
    /// The blocked call returns [`ClientError::Io`], and so does every later call on
    /// that connection: **an interrupted connection is finished.** A frame may have been
    /// half read, so nothing after it can be trusted to be a frame boundary, and the
    /// only thing left to do with the [`Connection`] is drop it. A [`Rows`] that was
    /// open on it is lost with it; a
    /// [resume token](crate::Rows::resume_token) taken earlier is still good on a new
    /// connection.
    ///
    /// Calling it again, or after the connection has been dropped or has already
    /// failed, does nothing.
    pub fn interrupt(&self) {
        let Some(link) = self.link.upgrade() else {
            return;
        };

        // The flag first: a reader woken by the shutdown must already find the
        // connection refused, or it could start one more read from buffered bytes.
        link.interrupted.store(true, Ordering::Release);

        // The only failure is a socket that is already not connected, which is the
        // state being asked for.
        let _ = link.transport.shutdown();
    }
}

impl std::fmt::Debug for Interrupter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Interrupter").finish_non_exhaustive()
    }
}

/// A connection to a Fjord server.
///
/// # Several streams, one socket, and no runtime
///
/// A write is a stream and a query is a stream, each with an id this client assigns.
/// The server interleaves them — since 9d-ii it reads, routes to a per-stream task and
/// goes back to reading — so frames arrive in whatever order the work finishes, and a
/// client that assumed its own order would drop other people's answers on the floor.
///
/// So frames for a stream this call is not waiting on are **parked**, not discarded,
/// and delivered when that stream is next read. That is the whole of the multiplexing,
/// and it is why several [`Rows`] can be open at once.
///
/// It is synchronous, deliberately. The server is async; a client written against the
/// wire format should need nothing of the server's runtime, and this is where that
/// claim is either true or not.
pub struct Connection {
    link: Arc<Link>,
    /// A read or a write failed, so the socket may be part-way through a frame.
    ///
    /// Reading on from there would decode the middle of a payload as a header, which
    /// surfaces as a wrong answer or a wild allocation rather than as the I/O error it
    /// was. Every later call is refused instead.
    failed: bool,
    schema: Arc<Schema>,
    hello: Hello,
    next_stream: u32,
    /// Frames read while awaiting a different stream.
    parked: HashMap<u32, VecDeque<(FrameKind, Vec<u8>)>>,
    /// Streams with work outstanding — what makes a bookmark from another connection,
    /// or one already finished, an error rather than a read that never returns.
    open: HashSet<u32>,
    /// Ids whose stream ended **cleanly**, ready to be claimed again.
    ///
    /// A monotonic counter is what a client wants until it is long-lived: the server
    /// keys a per-connection map by stream id, so ids that are never reused make that
    /// map grow with the query count rather than with concurrency
    /// (`bench/FINDINGS.md` §7). A pooled connection is exactly the shape that reaches
    /// it, and reuse is the client's half of the fix.
    ///
    /// **Only clean ends come back here.** An id is recycled where a `COMPLETE` was
    /// read and nothing is parked for it — anywhere the stream's fate is uncertain, the
    /// id is retired instead, because reusing one the server might still be writing to
    /// would splice two results together.
    free: Vec<u32>,
}

impl Connection {
    /// Connect over a Unix socket and complete the handshake.
    ///
    /// `assert_schema` sends the schema fingerprint as a **claim**. `true` is right for
    /// a producer: a disagreement is refused at the handshake instead of by writing
    /// facts nobody can read back. `false` sends `0`, which means "do not check" and is
    /// what a reader wants.
    ///
    /// # Errors
    ///
    /// [`ClientError::Io`] if the socket will not connect, or
    /// [`ClientError::Server`] if the server refuses the session — no such database, a
    /// schema that disagrees, or a write mode asked of a sealed database (`ops-I2`).
    pub fn connect(
        socket: &Path,
        database: &str,
        schema: Arc<Schema>,
        mode: Mode,
        assert_schema: bool,
    ) -> Result<Connection, ClientError> {
        let stream = UnixStream::connect(socket)?;
        Connection::over(stream, database, schema, mode, assert_schema)
    }

    /// Complete the handshake over a socket the caller already connected.
    ///
    /// **This is where a program applies its I/O policy**, and what
    /// [`connect`](Connection::connect) and [`connect_tcp`](Connection::connect_tcp) are
    /// written in terms of. Those two make a socket with no timeouts and wait for as
    /// long as the peer takes, the handshake included; a program that wants a bound
    /// makes the socket itself and sets one, or takes a [`Socket::interrupter`] first
    /// and ends the wait from another thread.
    ///
    /// `socket` is a connected [`UnixStream`], a connected
    /// [`TcpStream`](std::net::TcpStream), or a [`Socket`] made from either. It is used
    /// as it was given: `connect_tcp` turns Nagle's algorithm off and this does not, so
    /// a caller bringing a TCP stream wants `set_nodelay(true)` on it.
    ///
    /// A timeout set on the socket surfaces as [`ClientError::Io`] from whichever call
    /// it expires in, and that connection is then finished — see
    /// [`Interrupter::interrupt`], which leaves it in the same state for the same reason.
    ///
    /// # Errors
    ///
    /// As [`connect`](Connection::connect), less the failure to connect.
    pub fn over(
        socket: impl Into<Socket>,
        database: &str,
        schema: Arc<Schema>,
        mode: Mode,
        assert_schema: bool,
    ) -> Result<Connection, ClientError> {
        Connection::establish(socket.into(), database, schema, mode, assert_schema)
    }

    /// Connect to wherever `endpoint` says, and complete the handshake.
    ///
    /// The one entry point a caller holding an [`Address`](crate::Address) wants: the
    /// transport is a property of the address, so choosing between the two below is
    /// dispatch rather than a decision.
    ///
    /// # Errors
    ///
    /// As [`connect`](Connection::connect) and [`connect_tcp`](Connection::connect_tcp).
    pub fn open(
        endpoint: &crate::Endpoint,
        database: &str,
        schema: Arc<Schema>,
        mode: Mode,
        assert_schema: bool,
    ) -> Result<Connection, ClientError> {
        match endpoint {
            crate::Endpoint::Unix(path) => {
                Connection::connect(path, database, schema, mode, assert_schema)
            }
            crate::Endpoint::Tcp(authority) => {
                Connection::connect_tcp(authority, database, schema, mode, assert_schema)
            }
        }
    }

    /// The same handshake, over TCP.
    ///
    /// **What this is not is a different protocol.** The frames, the handshake and the
    /// stream multiplexing are identical — the transport is the only thing that changes,
    /// which is why it is one enum here rather than a second client. §2's
    /// `fjord://host:port/db` address form is what reaches it.
    ///
    /// The server end is default-closed (`ops-I10`) and only listens when an operator
    /// passed `--listen-tcp`, so a connection here means somebody opted in; nothing about
    /// *this* end asserts anything about who may.
    ///
    /// # Errors
    ///
    /// As [`connect`](Connection::connect), plus [`ClientError::Io`] if the address does
    /// not resolve.
    pub fn connect_tcp(
        address: &str,
        database: &str,
        schema: Arc<Schema>,
        mode: Mode,
        assert_schema: bool,
    ) -> Result<Connection, ClientError> {
        let stream = std::net::TcpStream::connect(address)?;

        // Small frames, answered one at a time: Nagle would hold a handshake back
        // waiting for company that is not coming.
        stream.set_nodelay(true)?;

        Connection::over(stream, database, schema, mode, assert_schema)
    }

    /// Open a **control session**: bound to no database, for lifecycle requests.
    ///
    /// Which exists because [`create`](Connection::create) names a database that does
    /// not exist yet, so there is nothing for the session to bind.
    ///
    /// **It carries no schema and claims nothing.** A claim is about a database, and this
    /// session has none — so there is nothing it could honestly assert, and asserting
    /// something anyway is what made a *default* schema load-bearing on a path that never
    /// reads one: a tool whose built-in schema was not the server's was refused at the
    /// handshake before it could create a database against the schema it actually meant.
    /// What the two ends still agree about is the protocol version and the catalogue.
    ///
    /// # Errors
    ///
    /// As [`connect`](Connection::connect).
    pub fn control(socket: &Path) -> Result<Connection, ClientError> {
        Connection::connect(
            socket,
            "",
            Arc::new(Schema::empty()),
            Mode::ReadWrite,
            false,
        )
    }

    /// A control session wherever `endpoint` says.
    ///
    /// # Errors
    ///
    /// As [`open`](Connection::open).
    pub fn control_at(endpoint: &crate::Endpoint) -> Result<Connection, ClientError> {
        Connection::open(
            endpoint,
            "",
            Arc::new(Schema::empty()),
            Mode::ReadWrite,
            false,
        )
    }

    fn establish(
        socket: Socket,
        database: &str,
        schema: Arc<Schema>,
        mode: Mode,
        assert_schema: bool,
    ) -> Result<Connection, ClientError> {
        let mut connection = Connection {
            link: socket.link,
            failed: false,
            schema,
            hello: Hello {
                version: 0,
                schema_fingerprint: 0,
                predicates: 0,
            },
            next_stream: 1,
            parked: HashMap::new(),
            free: Vec::new(),
            open: HashSet::new(),
        };

        // **Both halves of the claim, and they answer different questions.** The
        // number says "my schema is your schema", which is what a client holding the
        // whole of it means; the map says "these predicates are yours", which is the
        // only thing a client holding *part* of one can honestly say — an indexer that
        // writes six of twenty-seven predicates has a different whole-schema
        // fingerprint and is not wrong about anything ([I13](https://github.com/boxops-uk/fjord/blob/main/web/src/content/invariants.mdx#i13)).
        //
        // A Rust client computes both because it links the algorithm. That is not the
        // thing [D2](https://github.com/boxops-uk/fjord/blob/main/PLAN.md) rules out: what a *foreign*
        // client must not do is reimplement the canonical form, and one that carries a
        // constant simply sends no map.
        let (fingerprint, predicates) = if assert_schema {
            let identity = fjord_schema::fingerprint::identity(&connection.schema);

            (
                identity.schema(),
                identity
                    .predicates()
                    .iter()
                    .map(|(name, fingerprint)| (name.clone(), *fingerprint))
                    .collect(),
            )
        } else {
            (0, vec![])
        };

        connection.send(
            kinds::STARTUP,
            StreamId(0),
            &protocol::encode_startup(&Startup {
                version: protocol::VERSION,
                database: database.to_owned(),
                mode,
                schema_fingerprint: fingerprint,
                predicates,
            }),
        )?;

        let (kind, payload) = connection.recv_on(StreamId(0))?;

        if kind != kinds::READY {
            return Err(unexpected("a ready frame", kind));
        }

        let ready = protocol::decode_ready(&payload)?;

        // Checked here rather than trusted: the server checks the client's version too,
        // and a version that got past both ends would mean neither did.
        if ready.version != protocol::VERSION {
            return Err(ClientError::Protocol(format!(
                "this client speaks protocol {}, the server speaks {}",
                protocol::VERSION,
                ready.version
            )));
        }

        connection.hello = Hello {
            version: ready.version,
            schema_fingerprint: ready.schema_fingerprint,
            predicates: ready.predicates,
        };

        Ok(connection)
    }

    /// How many distinct stream ids this connection has had to invent.
    ///
    /// Diagnostic, and the guard for id reuse: a connection that recycles the ids of
    /// cleanly-ended streams stays at its high-water *concurrency* however many queries
    /// it runs, where one that counts upwards grows with the query count and takes the
    /// server's per-connection map with it (`bench/FINDINGS.md` §7).
    #[must_use]
    pub fn stream_ids_issued(&self) -> u32 {
        self.next_stream - 1
    }

    pub fn hello(&self) -> &Hello {
        &self.hello
    }

    /// A handle that ends this connection from another thread.
    ///
    /// Every call here that reads from the server waits for as long as the server takes,
    /// and the thread that is waiting cannot also be the one that gives up. Take this
    /// before making such a call, hand it to whatever keeps the deadline, and see
    /// [`Interrupter::interrupt`] for what the connection is afterwards.
    ///
    /// The handshake reads too, and by the time this can be called it is over: to
    /// bound that, take [`Socket::interrupter`] and connect with
    /// [`over`](Connection::over).
    #[must_use]
    pub fn interrupter(&self) -> Interrupter {
        Interrupter {
            link: Arc::downgrade(&self.link),
        }
    }

    #[must_use]
    pub fn schema(&self) -> &Arc<Schema> {
        &self.schema
    }

    // ---- writing ------------------------------------------------------------

    /// Write facts, all of one predicate, as one block on one write stream.
    ///
    /// References inside the facts may be **nested** — the whole target fact rather
    /// than an id — and the server interns them. That is what lets a producer keep no
    /// book of what it has already sent.
    ///
    /// # Errors
    ///
    /// [`ClientError::Server`] if the session may not write, the database is sealed, or
    /// the facts conflict with what is already there.
    pub fn write(
        &mut self,
        predicate: PredicateId,
        facts: &[WireFact],
    ) -> Result<Written, ClientError> {
        self.write_blocks(&[(predicate, facts)])
    }

    /// Write several blocks on one write stream.
    ///
    /// One stream, so the counts that come back describe the whole batch — and one
    /// `COPY_DONE`, so the server answers once rather than per block.
    ///
    /// # Errors
    ///
    /// As [`write`](Connection::write).
    pub fn write_blocks(
        &mut self,
        blocks: &[(PredicateId, &[WireFact])],
    ) -> Result<Written, ClientError> {
        self.write_stream(blocks, false).map(|(written, _)| written)
    }

    /// The same, and **say what each fact was called**.
    ///
    /// The ids of the top-level facts, in the order they were sent — a nested target is
    /// referenced rather than ingested in its own right and does not appear. A
    /// deduplicated fact still has one: the id it already had, which is the answer a
    /// caller caching it wants.
    ///
    /// **What this is for is a caller interning a little of it itself.** A reference on
    /// the way in may be the whole target fact, which is what lets a producer keep no
    /// book of what it has sent. That is right until one target is referenced ten
    /// thousand times and the producer is re-sending the same bytes to be looked up and
    /// thrown away each time; knowing the id lets it send that target once and reference
    /// it by id thereafter.
    ///
    /// # Errors
    ///
    /// As [`write_blocks`](Connection::write_blocks), plus
    /// [`ClientError::Protocol`] if the server completes the stream without reporting
    /// them — which is a server that predates the frame.
    pub fn write_blocks_reporting_ids(
        &mut self,
        blocks: &[(PredicateId, &[WireFact])],
    ) -> Result<(Written, Vec<FactId>), ClientError> {
        let (written, ids) = self.write_stream(blocks, true)?;

        let ids = ids.ok_or_else(|| {
            ClientError::Protocol(
                "this server completed the write without reporting ids, so it predates \
                 them — write without asking for ids, or upgrade it"
                    .to_owned(),
            )
        })?;

        Ok((written, ids))
    }

    fn write_stream(
        &mut self,
        blocks: &[(PredicateId, &[WireFact])],
        want_ids: bool,
    ) -> Result<(Written, Option<Vec<FactId>>), ClientError> {
        let stream = self.claim_stream();

        let opening = if want_ids {
            kinds::OPEN_WRITE_IDS
        } else {
            kinds::OPEN_WRITE
        };

        self.send(opening, stream, &[])?;

        let (kind, _) = self.recv_stream_frame(stream)?;
        if kind != FrameKind::COPY_IN_RESPONSE {
            self.open.remove(&stream.0);
            return Err(unexpected("a copy-in response", kind));
        }

        for (predicate, facts) in blocks {
            let mut block = vec![];
            encode_block(&mut block, &self.schema, *predicate, facts)?;
            self.send(FrameKind::COPY_DATA, stream, &block)?;
        }

        self.send(FrameKind::COPY_DONE, stream, &[])?;

        // **The ids arrive before the completion, as a profile does** — so a stream that
        // reports them is two frames and one that does not is one, and neither has to be
        // told apart from the other by anything but its kind.
        let (mut kind, mut payload) = self.recv_stream_frame(stream)?;
        let mut ids = None;

        if kind == kinds::IDS {
            ids = Some(protocol::decode_ids(&payload)?);
            (kind, payload) = self.recv_stream_frame(stream)?;
        }

        self.release_stream(stream);

        if kind != kinds::COMPLETE {
            return Err(unexpected("a complete frame", kind));
        }

        let (created, deduped) = protocol::decode_complete(&payload)?;
        Ok((Written { created, deduped }, ids))
    }

    // ---- querying -----------------------------------------------------------

    /// Start a query, and read its **row descriptor**.
    ///
    /// The descriptor comes first because a query's shape comes from its *head* rather
    /// than from any predicate — `{a = X, b = Y}` is a record no predicate declares —
    /// and it arrives once per stream rather than once per field per row.
    ///
    /// No rows are read here. What comes back is a [`Rows`] bookmark; pulling from it
    /// is what draws them, and stopping is what makes `\more` possible.
    ///
    /// # Errors
    ///
    /// [`ClientError::Server`] with [`ErrorCode::BadQuery`](fjord_wire::ErrorCode)
    /// if it does not compile — carrying the compiler's own rendered diagnostics.
    pub fn query(&mut self, sigla: &str) -> Result<Rows, ClientError> {
        self.start_query(sigla, kinds::QUERY)
    }

    /// Start a query **and ask what it examined**.
    ///
    /// The answer lands on [`Rows::profile`] once the result ends, because the tally
    /// is not final until the last chunk has run. Everything else is
    /// [`query`](Connection::query) — same rows, same paging, same cursor.
    ///
    /// # Errors
    ///
    /// As [`query`](Connection::query).
    pub fn query_profiled(&mut self, sigla: &str) -> Result<Rows, ClientError> {
        self.start_query(sigla, kinds::QUERY_PROFILE)
    }

    /// Run a query as a **page**: at most `limit` rows, carrying on from `cursor`.
    ///
    /// `cursor` is `None` for the first page, and afterwards the previous page's
    /// [`Rows::resume_token`]. The token is opaque here — it is the engine's cursor
    /// as bytes — and it is checked against the plan that made it, so the same query
    /// text has to be passed with it.
    ///
    /// **What this buys is a caller that does not hold the connection.** An ordinary
    /// [`query`](Connection::query) streams its whole result on one stream, so
    /// "page two" means the connection that asked for page one; and there is no
    /// workaround in the language, since "everything after key K" cannot be written.
    /// A page hands the position back instead.
    ///
    /// `limit` of zero means no limit, which is exactly what
    /// [`query`](Connection::query) asks.
    ///
    /// # Errors
    ///
    /// As [`query`](Connection::query), plus [`ClientError::Server`] if the token
    /// does not belong to this query's plan.
    pub fn query_page(
        &mut self,
        sigla: &str,
        limit: u64,
        cursor: Option<&[u8]>,
    ) -> Result<Rows, ClientError> {
        let payload = protocol::encode_page(&protocol::Page {
            limit,
            cursor: cursor.unwrap_or_default().to_vec(),
            query: sigla.to_owned(),
        });

        self.start_query_with(kinds::QUERY_PAGE, &payload)
    }

    /// **How many rows a query has**, without receiving them.
    ///
    /// The same plan and the same executor as [`query`](Connection::query); what
    /// differs is that the server counts instead of encoding. That is the part that
    /// costs — `bench/FINDINGS.md` §9 puts row encoding at 1.5× the executor's own
    /// work and the wire above it at another 3.6× — so counting a large result is a
    /// different order of expense from receiving one and calling `.len()`.
    ///
    /// **Not aggregation in the language.** sigla has no `count`, and this does not
    /// give it one: a query still answers rows, and this asks a question *about* the
    /// answer. It is what a search UI needs to say "1,234 results" honestly.
    ///
    /// # Errors
    ///
    /// As [`query`](Connection::query).
    pub fn count(&mut self, sigla: &str) -> Result<u64, ClientError> {
        let stream = self.claim_stream();
        self.send(kinds::QUERY_COUNT, stream, sigla.as_bytes())?;

        let (kind, payload) = self.recv_stream_frame(stream)?;
        if kind != kinds::COUNT {
            self.open.remove(&stream.0);
            return Err(unexpected("a count", kind));
        }

        let count = u64::from_le_bytes(
            payload
                .get(..8)
                .ok_or_else(|| ClientError::Protocol("a truncated count".to_owned()))?
                .try_into()
                .map_err(|_| ClientError::Protocol("a truncated count".to_owned()))?,
        );

        // The stream still owes a `COMPLETE`, and reading it here is what lets the
        // id be recycled — a stream left half-read is one that never comes back.
        let (kind, _) = self.recv_stream_frame(stream)?;
        self.release_stream(stream);

        if kind != kinds::COMPLETE {
            return Err(unexpected("a complete frame", kind));
        }

        Ok(count)
    }

    /// **The schema this session can ask about**, fetched from the server.
    ///
    /// Not the one this connection was built with, and the difference is the point: a
    /// database carries the schema it was created against
    /// ([I13](https://github.com/boxops-uk/fjord/blob/main/web/src/content/invariants.mdx#i13)), so a client's built-in copy is its own
    /// opinion and this is the answer. It includes the predicates the *server* answers
    /// (`fjord.db.List`), because the question is what can be asked here.
    ///
    /// Read back with [`recover`](fjord_schema::syntax::recover) rather than with
    /// ordinary lowering, so the ids in it are the server's — which is what makes a
    /// plan compiled from it name the predicates the server would name.
    ///
    /// # Errors
    ///
    /// [`ClientError::Server`] if the server declines, or
    /// [`ClientError::Protocol`] if what comes back is not a schema.
    pub fn served_schema(&mut self) -> Result<Schema, ClientError> {
        let source = self.served_schema_source()?;

        // **Marked here, or `is_virtual` lies to every client-side consumer.** The
        // printed form carries no virtual marker — virtuality is the reserved
        // namespace, not syntax — so a recovered schema has nothing marked and an
        // expander holding a catalogue row would take it for a stored fact.
        fjord_schema::syntax::recover("the schema this server serves", &source)
            .map(Schema::with_reserved_virtual)
            .map_err(ClientError::Protocol)
    }

    /// The served schema as **type trees** — every predicate, with both sides of its
    /// arrow as a descriptor.
    ///
    /// **What a client uses instead of writing the shapes out by hand.** A fact's values
    /// go on the wire positionally against the predicate's declared type, so a producer
    /// needs that type before it can encode; deriving it here is what lets a client
    /// build records by field *name* and stop caring which order a schema declares them
    /// in. A Rust client can lower [`served_schema_source`](Self::served_schema_source)
    /// instead, because it links the schema front end — this is the answer for one that
    /// does not, which is every client in another language.
    ///
    /// # Errors
    ///
    /// [`ClientError::Server`] if the server declines, or
    /// [`ClientError::Protocol`] if the reply is not a descriptor list — including a
    /// descriptor carrying a tag this build has no case for, which is a peer built
    /// before a scalar family was added and is refused rather than misread.
    pub fn served_types(&mut self) -> Result<Vec<fjord_wire::PredicateDesc>, ClientError> {
        let stream = self.claim_stream();
        self.send(kinds::TYPES, stream, &[])?;

        let (kind, payload) = self.recv_stream_frame(stream)?;
        self.release_stream(stream);

        if kind != kinds::TYPES_REPLY {
            return Err(unexpected("a type descriptor list", kind));
        }

        fjord_wire::decode_types(&payload).map_err(|why| ClientError::Protocol(format!("{why}")))
    }

    /// The same, as the text the server sent.
    ///
    /// What a shell prints for `:schema`: comments and layout are the printer's rather
    /// than anybody's, but it is the source form, so it reads as a schema rather than
    /// as a dump of one.
    ///
    /// # Errors
    ///
    /// As [`served_schema`](Connection::served_schema).
    pub fn served_schema_source(&mut self) -> Result<String, ClientError> {
        let stream = self.claim_stream();
        self.send(kinds::SCHEMA, stream, &[])?;

        let (kind, payload) = self.recv_stream_frame(stream)?;
        self.release_stream(stream);

        if kind != kinds::SCHEMA_REPLY {
            return Err(unexpected("a schema", kind));
        }

        String::from_utf8(payload)
            .map_err(|_| ClientError::Protocol("a schema that is not UTF-8".to_owned()))
    }

    /// **What facts do these ids name?** One answer each, in the order asked: the key, or
    /// which kind of nothing was there — a *missing* stored fact, which is corruption, or
    /// a row of a predicate the server **answers rather than stores**, whose listing has
    /// simply moved on. See [`Found`](fjord_wire::protocol::Found).
    ///
    /// A row carries a reference as a `FactId`, because that is what a reference is once
    /// stored, and sigla cannot ask what one names — a query names a fact by its key. So
    /// this is how a client holding `#3:7` reaches the declaration behind it, and it is
    /// what [`Expander`](crate::expand::Expander) is built on.
    ///
    /// # The schema is a parameter, and it has to be
    ///
    /// The reply is **schema-driven** — each key is encoded against its own predicate's
    /// key type, with no descriptor to carry the shape — so it can only be read against
    /// the schema the *server* encoded it with. That is
    /// [`served_schema`](Connection::served_schema)'s answer, not this connection's own
    /// copy: a reader makes no claim about the schema, so `self.schema` here may be this
    /// build's built-in one while the database was created against something else
    /// ([I13](https://github.com/boxops-uk/fjord/blob/main/web/src/content/invariants.mdx#i13)). Passing the wrong one does not fail
    /// loudly — it decodes the bytes as a different shape — so the caller names it
    /// rather than this having an opinion.
    ///
    /// Rows have no such problem: the server sends a descriptor and they decode against
    /// that.
    ///
    /// # `digest` is what a virtual id's own listing is checked against
    ///
    /// The entry in [`Rows::listing_digests`](crate::rows::Rows::listing_digests) for
    /// the predicate these ids name, or `None` for an id that came from anywhere else — typed
    /// by hand, say. `fjord.db.List`'s rows are a position in a listing rather than a
    /// stored identity, so a database created or removed since can renumber it under
    /// an id that still *resolves*, only to the wrong row. Naming the digest lets the
    /// server refuse that by name instead of answering it; naming none resolves as it
    /// always did, which is the only honest answer when there is nothing to check
    /// against.
    ///
    /// # Errors
    ///
    /// [`ClientError::Server`] if the server declines — an id naming a predicate it does
    /// not have, a virtual one whose listing has moved since `digest` was minted, or a
    /// virtual one asked about with no digest reachable at all — or
    /// [`ClientError::Protocol`] if what comes back is not an answer to this question.
    pub fn fetch(
        &mut self,
        schema: &Schema,
        ids: &[FactId],
        digest: Option<u64>,
    ) -> Result<Vec<fjord_wire::protocol::Found>, ClientError> {
        // No round trip for nothing: a row with no references at all is the common case
        // in a query somebody narrowed by hand, and it should cost what it did before
        // expansion existed.
        if ids.is_empty() {
            return Ok(vec![]);
        }

        if ids.len() > protocol::MAX_FETCH {
            return Err(ClientError::Protocol(format!(
                "a fetch names {} ids, and {} is the most one may carry",
                ids.len(),
                protocol::MAX_FETCH
            )));
        }

        let stream = self.claim_stream();
        self.send(kinds::FETCH, stream, &protocol::encode_fetch(ids, digest))?;

        let answer = self.recv_stream_frame(stream);
        if answer.is_ok() {
            // `FETCHED` is the successful terminal frame. An error originating on
            // this stream was already released by `recv_stream_frame`; a session
            // error on stream zero says nothing about this fetch, so it must leave
            // the id claimed here.
            self.release_stream(stream);
        }

        let (kind, payload) = match answer {
            Ok(answer) => answer,

            // **A server that predates the question says so as a protocol fault.** An
            // unrecognised frame kind is handed up intact by the framing layer rather
            // than failing the decode, precisely so a peer can be told it — and a server
            // built before this frame existed answers `no handler for frame kind F`,
            // which is not a sentence anybody can act on, and whose remedy is not in it.
            //
            // **Named as the likely cause rather than the certain one**, because the code
            // is shared: `ErrorCode::Protocol` also carries a wire fault, so a server that
            // failed to encode a reply arrives here too. That case means a damaged
            // database rather than an old binary, so this says which is usual, gives the
            // remedy for it, and passes the server's own words along for the rest.
            Err(ClientError::Server {
                code: fjord_wire::ErrorCode::Protocol,
                message,
            }) => {
                return Err(ClientError::Unsupported(format!(
                    "this server did not accept a fetch frame, so a reference cannot be \
                     expanded into the fact it names — usually that means a build from \
                     before expansion existed, and restarting it with a current one is \
                     the fix. The server said: {message}"
                )));
            }

            Err(other) => return Err(other),
        };

        if kind != kinds::FETCHED {
            return Err(unexpected("the facts some ids name", kind));
        }

        Ok(protocol::decode_fetched(&payload, schema, ids)?)
    }

    fn start_query(&mut self, sigla: &str, kind: FrameKind) -> Result<Rows, ClientError> {
        self.start_query_with(kind, sigla.as_bytes())
    }

    fn start_query_with(&mut self, kind: FrameKind, payload: &[u8]) -> Result<Rows, ClientError> {
        let stream = self.claim_stream();
        self.send(kind, stream, payload)?;

        let (kind, payload) = self.recv_stream_frame(stream)?;
        if kind != FrameKind::ROW_DESCRIPTION {
            self.open.remove(&stream.0);
            return Err(unexpected("a row description", kind));
        }

        let (desc, _) = decode_desc(&payload)?;

        // One interner per result, built from the schema's: the descriptor names fields
        // no predicate declares, so they have to be minted somewhere, and a per-result
        // namespace is the smallest thing that can hold them.
        let mut interner = LocalInterner::new(self.schema.interner().clone());
        let ty = desc.to_ty(&mut interner);

        Ok(Rows::new(stream, desc, ty, interner))
    }

    /// Pull the next row, or `None` once the result is finished.
    ///
    /// # Errors
    ///
    /// [`ClientError::Protocol`] if the bookmark is not this connection's, or if it is
    /// already finished.
    pub fn next_row(
        &mut self,
        rows: &mut Rows,
    ) -> Result<Option<fjord_wire::WireValue>, ClientError> {
        if rows.finished() {
            return Ok(None);
        }

        self.check_open(rows)?;

        let (kind, payload) = self.recv_row_frame(rows)?;

        // Sent once, just before the result ends. Taken here rather than in a
        // separate call so a caller that only pulls rows still ends up holding it.
        if kind == kinds::PROFILE {
            rows.set_profile(protocol::decode_profile(&payload)?);
            return self.next_row(rows);
        }

        // Sent once, right after the row description — unlike `PROFILE` and
        // `RESUME`, before the first row rather than after the last, since a row can
        // carry a virtual id from the first one. Handled the same way regardless:
        // transparently, so a caller that only pulls rows never sees the frame.
        if kind == kinds::LISTING_DIGEST {
            let (predicate, digest) = protocol::decode_listing_digest(&payload)?;
            rows.set_listing_digest(predicate, digest)?;
            return self.next_row(rows);
        }

        // Like the profile: sent once, just before the result ends, and taken here
        // rather than in a separate call so a caller that only pulls rows still ends
        // up holding it.
        if kind == kinds::RESUME {
            rows.set_resume(payload);
            return self.next_row(rows);
        }

        if kind == kinds::COMPLETE {
            let (sent, _) = protocol::decode_complete(&payload)?;
            self.release_stream(rows.stream());
            rows.finish(sent)?;
            return Ok(None);
        }

        if kind != FrameKind::DATA_ROW {
            return Err(unexpected("a data row", kind));
        }

        Ok(Some(rows.decode(&payload, &self.schema)?))
    }

    /// Pull up to `limit` rows, and **stop**.
    ///
    /// This is the page. The stream stays open across the pause and the next call
    /// carries on where this one left off — which is not a client-side buffer being
    /// drained but the server genuinely parked: its outbound queue for this stream
    /// fills, its query loop suspends holding a bytes-only
    /// [`Cursor`](https://github.com/boxops-uk/fjord/blob/main/crates/fjord-engine/src/iter.rs), and the snapshot is already
    /// released at the chunk boundary ([I8](https://github.com/boxops-uk/fjord/blob/main/web/src/content/invariants.mdx#i8)). A pause
    /// of a millisecond and a pause of an hour cost the server the same thing.
    ///
    /// That is what `\more` is, and what makes it the first interactive exerciser of
    /// [I4](https://github.com/boxops-uk/fjord/blob/main/web/src/content/invariants.mdx#i4).
    ///
    /// # Errors
    ///
    /// As [`next_row`](Connection::next_row).
    pub fn take(
        &mut self,
        rows: &mut Rows,
        limit: usize,
    ) -> Result<Vec<fjord_wire::WireValue>, ClientError> {
        let mut page = Vec::with_capacity(limit.min(1024));

        while page.len() < limit {
            match self.next_row(rows)? {
                Some(row) => page.push(row),
                None => break,
            }
        }

        Ok(page)
    }

    /// Pull every remaining row.
    ///
    /// Convenience, and named for what it costs: a result of unknown size is held in
    /// memory here. [`take`](Connection::take) is what a shell wants.
    ///
    /// # Errors
    ///
    /// As [`next_row`](Connection::next_row).
    pub fn drain(&mut self, rows: &mut Rows) -> Result<Vec<fjord_wire::WireValue>, ClientError> {
        let mut all = vec![];
        while let Some(row) = self.next_row(rows)? {
            all.push(row);
        }
        Ok(all)
    }

    /// Stop a result early, in band, and answer with how many rows the server sent.
    ///
    /// A cancel is an **early end, not a failure**: the server completes the stream
    /// with what it had sent, and a client that asked for one is not owed an error. So
    /// the rows already in flight are read and dropped rather than left in the socket
    /// for the next stream to trip over.
    ///
    /// # Errors
    ///
    /// As [`next_row`](Connection::next_row).
    pub fn cancel(&mut self, rows: &mut Rows) -> Result<u64, ClientError> {
        if rows.finished() {
            return Ok(rows.sent());
        }

        self.check_open(rows)?;
        self.send(kinds::CANCEL, rows.stream(), &[])?;
        self.read_out(rows)
    }

    /// Read a result to its end **without decoding a row**, and answer with how many
    /// the server sent.
    ///
    /// The query runs in full — every frame the server would have sent is sent, framed
    /// and read here — and the only thing that does not happen is decoding a row into a
    /// [`WireValue`](fjord_wire::WireValue), which is the client's cost and nobody
    /// else's. That is what makes it the right consumer for a load generator: decoding
    /// rows made a co-resident client take ~40% of the machine, so a throughput number
    /// measured with [`drain`](Connection::drain) is partly a measurement of the client
    /// (`bench/FINDINGS.md` §18).
    ///
    /// It is **not** [`cancel`](Connection::cancel): nothing is cut short, so the
    /// server does the whole scan. A number taken over a cancelled result would be a
    /// number about the first chunk.
    ///
    /// # Errors
    ///
    /// As [`next_row`](Connection::next_row).
    pub fn discard(&mut self, rows: &mut Rows) -> Result<u64, ClientError> {
        if rows.finished() {
            return Ok(rows.sent());
        }

        self.check_open(rows)?;
        self.read_out(rows)
    }

    /// Read frames on this result until it completes, dropping the rows.
    ///
    /// The rows already in flight are read rather than left in the socket for the next
    /// stream to trip over — which is why a cancel ends here too rather than simply
    /// forgetting the stream.
    fn read_out(&mut self, rows: &mut Rows) -> Result<u64, ClientError> {
        loop {
            let (kind, payload) = self.recv_row_frame(rows)?;

            match kind {
                // Counted rather than merely dropped, so the tally at the end still
                // means "everything the server said it sent reached here".
                FrameKind::DATA_ROW => rows.skip(),
                _ if kind == kinds::PROFILE => {
                    rows.set_profile(protocol::decode_profile(&payload)?);
                }
                _ if kind == kinds::LISTING_DIGEST => {
                    let (predicate, digest) = protocol::decode_listing_digest(&payload)?;
                    rows.set_listing_digest(predicate, digest)?;
                }
                _ if kind == kinds::RESUME => rows.set_resume(payload),
                _ if kind == kinds::COMPLETE => {
                    let (sent, _) = protocol::decode_complete(&payload)?;
                    self.release_stream(rows.stream());
                    rows.finish(sent)?;
                    return Ok(sent);
                }
                other => return Err(unexpected("a data row or a complete frame", other)),
            }
        }
    }

    // ---- lifecycle ----------------------------------------------------------

    /// Create a database, and answer with the provisional instance it was given.
    ///
    /// `schema` is **resolved source** — the union of an entry file and its imports —
    /// or empty for "the server's own". Source rather than a fingerprint because the
    /// database has to embed it, and resolved by the caller because the files are on
    /// the caller's machine.
    ///
    /// # Errors
    ///
    /// [`ClientError::Server`] if the server declines — a name already taken, a name
    /// that cannot be a directory, a schema it will not accept, or a read-only session
    /// asking.
    pub fn create(&mut self, database: &str, schema: &str) -> Result<String, ClientError> {
        match self.control_request(ControlOp::Create, database, false, schema)? {
            ControlReply::Created { instance } => Ok(instance),
            other => Err(mismatched(&other)),
        }
    }

    /// Seal a database.
    ///
    /// # Errors
    ///
    /// [`ClientError::Server`] if the server declines — no such database, or one
    /// holding no facts without `allow_zero_facts`.
    pub fn finish(
        &mut self,
        database: &str,
        allow_zero_facts: bool,
    ) -> Result<Sealed, ClientError> {
        match self.control_request(ControlOp::Finish, database, allow_zero_facts, "")? {
            ControlReply::Finished {
                fingerprint,
                facts,
                bytes,
                already_complete,
            } => Ok(Sealed {
                fingerprint,
                facts,
                bytes,
                already_complete,
            }),
            other => Err(mismatched(&other)),
        }
    }

    /// Delete a database.
    ///
    /// # Errors
    ///
    /// [`ClientError::Server`] if the server declines — no such database, or one a
    /// session still holds ([`ErrorCode::InUse`](fjord_wire::ErrorCode), which is
    /// the one worth retrying).
    pub fn remove(&mut self, database: &str) -> Result<(), ClientError> {
        match self.control_request(ControlOp::Remove, database, false, "")? {
            ControlReply::Removed => Ok(()),
            other => Err(mismatched(&other)),
        }
    }

    fn control_request(
        &mut self,
        op: ControlOp,
        database: &str,
        allow_zero_facts: bool,
        schema: &str,
    ) -> Result<ControlReply, ClientError> {
        let stream = self.claim_stream();

        self.send(
            kinds::CONTROL,
            stream,
            &protocol::encode_control(&Control {
                op,
                database: database.to_owned(),
                allow_zero_facts,
                schema: schema.to_owned(),
            }),
        )?;

        let (kind, payload) = self.recv_stream_frame(stream)?;
        self.release_stream(stream);

        if kind != kinds::CONTROL_REPLY {
            return Err(unexpected("a control reply", kind));
        }

        Ok(protocol::decode_control_reply(&payload)?)
    }

    // ---- frames -------------------------------------------------------------

    /// A stream id, marked as having work outstanding.
    ///
    /// A recycled one first — see [`free`](Self::free) for why a long-lived connection
    /// must not simply count upwards.
    fn claim_stream(&mut self) -> StreamId {
        let stream = StreamId(match self.free.pop() {
            Some(id) => id,
            None => {
                let id = self.next_stream;
                self.next_stream += 1;
                id
            }
        });

        self.open.insert(stream.0);
        stream
    }

    /// A stream that ended cleanly: no longer outstanding, and its id claimable again.
    ///
    /// The parked check is the guard. A queue with anything in it means a frame for
    /// this id arrived that nobody read, so the id's story is not over and handing it
    /// to the next query would deliver that frame to the wrong result.
    fn release_stream(&mut self, stream: StreamId) {
        self.open.remove(&stream.0);

        if self.parked.get(&stream.0).is_none_or(VecDeque::is_empty) {
            self.parked.remove(&stream.0);
            self.free.push(stream.0);
        }
    }

    fn check_open(&self, rows: &Rows) -> Result<(), ClientError> {
        if self.open.contains(&rows.stream().0) {
            return Ok(());
        }

        Err(ClientError::Protocol(format!(
            "stream {} has no result outstanding on this connection",
            rows.stream().0
        )))
    }

    fn send(
        &mut self,
        kind: FrameKind,
        stream: StreamId,
        payload: &[u8],
    ) -> Result<(), ClientError> {
        self.refuse_if_finished()?;

        let mut out = Vec::with_capacity(frame::HEADER_LEN + payload.len());
        encode_frame(&mut out, kind, stream, payload)?;

        let mut socket = &self.link.transport;
        if let Err(error) = socket.write_all(&out) {
            self.failed = true;
            return Err(error.into());
        }

        Ok(())
    }

    /// Refuse to touch a socket that was interrupted or that failed mid-frame.
    ///
    /// Asked before every read and write, and before a parked frame is handed out: a
    /// frame parked before the failure is whole, but delivering it would let a result
    /// carry on a little way down a connection that cannot finish it.
    fn refuse_if_finished(&self) -> Result<(), ClientError> {
        let why = if self.link.interrupted.load(Ordering::Acquire) {
            "it was interrupted"
        } else if self.failed {
            "an earlier read or write on it failed"
        } else {
            return Ok(());
        };

        Err(ClientError::Io(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            format!("this connection is finished: {why}"),
        )))
    }

    /// The next frame for an open **query result**, marking `rows` terminal if the
    /// server ends it with an error.
    ///
    /// The stream release belongs to [`recv_stream_frame`](Self::recv_stream_frame),
    /// because an error can arrive before a [`Rows`] exists or on a count. This layer
    /// adds the bookmark transition that only an open row result has.
    fn recv_row_frame(&mut self, rows: &mut Rows) -> Result<(FrameKind, Vec<u8>), ClientError> {
        let stream = rows.stream();
        let frame = self.recv_stream_frame(stream);
        if frame.is_err() && !self.open.contains(&stream.0) {
            rows.mark_errored();
        }
        frame
    }

    /// Receive on one claimed stream, releasing it if the server's terminal frame is
    /// `ERROR` rather than the success frame its caller expects.
    ///
    /// Kept below [`Rows`]: query compilation and cursor validation can fail before a
    /// bookmark exists, while count never has one. The originating stream is checked:
    /// a session-level error on stream zero may surface while waiting here and does not
    /// prove that this stream's task ended.
    fn recv_stream_frame(&mut self, stream: StreamId) -> Result<(FrameKind, Vec<u8>), ClientError> {
        let (origin, kind, payload) = self.recv_frame_on(stream)?;

        if kind == FrameKind::ERROR && origin == stream {
            // The kind is enough to prove this stream ended even if its payload is
            // malformed and cannot be decoded into `ClientError::Server`.
            self.release_stream(stream);
        }

        raise_if_error((kind, payload))
    }

    /// The next frame **for `stream`**, parking anything that arrives for another.
    ///
    /// An error on stream 0 is raised wherever it lands: stream 0 is the session
    /// rather than a unit of work, so a fault there is not something to park for a
    /// reader that may never come.
    fn recv_on(&mut self, stream: StreamId) -> Result<(FrameKind, Vec<u8>), ClientError> {
        let (_, kind, payload) = self.recv_frame_on(stream)?;
        raise_if_error((kind, payload))
    }

    /// The next frame relevant to `stream`, retaining which stream actually sent it.
    fn recv_frame_on(
        &mut self,
        stream: StreamId,
    ) -> Result<(StreamId, FrameKind, Vec<u8>), ClientError> {
        self.refuse_if_finished()?;

        if let Some(frame) = self.parked.get_mut(&stream.0).and_then(VecDeque::pop_front) {
            return Ok((stream, frame.0, frame.1));
        }

        loop {
            let (header, payload) = self.recv_any()?;

            if header.stream == stream {
                return Ok((header.stream, header.kind, payload));
            }

            if header.stream == StreamId(0) && header.kind == FrameKind::ERROR {
                return Ok((header.stream, header.kind, payload));
            }

            self.parked
                .entry(header.stream.0)
                .or_default()
                .push_back((header.kind, payload));
        }
    }

    fn recv_any(&mut self) -> Result<(FrameHeader, Vec<u8>), ClientError> {
        self.refuse_if_finished()?;

        let frame = read_frame(&self.link.transport);

        // Any failure, a header that does not decode included: each leaves the socket
        // somewhere other than a frame boundary.
        if frame.is_err() {
            self.failed = true;
        }

        frame
    }
}

fn read_frame(mut socket: &Transport) -> Result<(FrameHeader, Vec<u8>), ClientError> {
    let mut head = [0u8; frame::HEADER_LEN];
    socket.read_exact(&mut head)?;

    let header = frame::decode_header(&head)?;

    let mut payload = vec![0u8; header.length as usize];
    socket.read_exact(&mut payload)?;

    Ok((header, payload))
}

impl std::fmt::Debug for Connection {
    /// By hand, because the socket and the schema have nothing useful to show and the
    /// session does: what was agreed, and what is still in flight.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("hello", &self.hello)
            .field("open_streams", &self.open.len())
            .field(
                "parked_frames",
                &self.parked.values().map(VecDeque::len).sum::<usize>(),
            )
            .finish()
    }
}

/// Turn an error frame into an error, and leave everything else alone.
fn raise_if_error(frame: (FrameKind, Vec<u8>)) -> Result<(FrameKind, Vec<u8>), ClientError> {
    let (kind, payload) = frame;

    if kind != FrameKind::ERROR {
        return Ok((kind, payload));
    }

    let (code, message) = protocol::decode_error(&payload)?;
    Err(ClientError::Server { code, message })
}

fn unexpected(wanted: &str, got: FrameKind) -> ClientError {
    ClientError::Protocol(format!("expected {wanted}, got `{got}`"))
}

fn mismatched(reply: &ControlReply) -> ClientError {
    ClientError::Protocol(format!(
        "the server answered a different operation than the one asked: {reply:?}"
    ))
}
