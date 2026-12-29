# Changelog

Fjord DB. Dates are the release date; `0.x` is a pre-release series and the on-disk format is
not promised to be stable across its minor versions — a database written by one is read by the
version that wrote it. What *is* promised inside a series is the append-only discipline the
format stamp and the marker table enforce: nothing already written is renumbered.

## 0.7.0 — 2026-12-29

**The client has a seam for the program's I/O policy.** A caller can hand `fjord-client` a
socket it made and configured, end a blocked call from another thread, and rely on a
connection that failed mid-frame refusing to be used again.

**A minor because two published crates gained API**, `fjord-client` and `fjord-db`.
Nothing on disk or on the wire moved: the storage codec, the format stamp and the protocol
are `0.6.3`'s, a database written by that version reads here, and a `0.6.3` client and a
`0.7.0` server talk to each other as before. `fjord-schema` and `fjord-wire` are
republished at this number with exactly the code they had, and `Boxops.Fjord.Client` is
`0.7.0` with no source change. `Boxops.Fjord.Indexer` took `0.7.0` at the last release and
is not republished.

### A program can apply its I/O policy to a client connection · `Connection::over`, `Interrupter`

`fjord-client` has always said that timeouts belong to the program, and the program could
not apply one: the socket was made inside `connect`, `connect_tcp` and `open` and held
privately, so a peer that accepted and said nothing blocked the handshake for ever, a
server that stopped mid-result blocked the read for ever, and nothing a caller held could
end either (#97).

- **`Connection::over`** completes the handshake over a socket the caller already
  connected and configured — a `UnixStream`, a `TcpStream`, or a `Socket` made from either.
  A read timeout set on it bounds every read, the handshake's included. `connect` and
  `connect_tcp` are now written in terms of it and behave as they did. `over` uses the
  socket as given, so a caller bringing a TCP stream sets `set_nodelay(true)` itself.
- **`Interrupter`** ends a connection from another thread: `interrupt()` shuts the socket
  down and the blocked call returns `ClientError::Io`. `Socket::interrupter` gives one
  before the handshake and `Connection::interrupter` the same handle after it. It holds the
  socket weakly, so one that outlives its connection keeps nothing open.
- **A failed connection refuses further use.** After an interrupt, a read or write that
  failed or timed out, or a frame header that does not decode, every later call on that
  connection is `ClientError::Io` with kind `NotConnected`. A frame may have been half
  read, and the alternative is decoding the middle of a payload as a header. Drop the
  connection and open another; a resume token taken earlier is still good on the new one.

`fjord-db` re-exports `Interrupter` and `Socket`. Additions only: nothing on the wire
moved, `ClientError` has no new variant, and no existing signature changed. The one
difference a caller could observe is the third point — a second call on a connection whose
first call failed in I/O now gets the refusal above instead of whatever the socket would
have said.

### The .NET build no longer fails on an advisory against a package it never chose

GHSA-2fmv-rv2c-59x7 was published against `System.Security.Cryptography.Pkcs` 9.0.0, which
the indexer resolves through the MSBuild packages Buildalyzer depends on. The solution
builds with `-warnaserror`, so every branch went red without anything in the tree changing.
`Boxops.Fjord.Indexer` now names 9.0.23 directly, which lifts the version for it and for
the test project (#99). The indexer's version did not move, so the `0.7.0` on nuget.org is
the build that still resolves 9.0.0.

## 0.6.3 — 2026-10-10

**The query language learned two things, the .NET indexer learned four, one schema moved,
and `fjord serve` no longer leaves a socket behind when it is killed during startup.**
Nothing on disk, on the wire or in a published crate's API changed: the storage codec, the
format stamp and the protocol are `0.6.2`'s, and `fjord-schema`, `fjord-wire`,
`fjord-client` and `fjord-db` are republished at this number with exactly the code they had.
A patch for that reason. The schema that moved is the indexer's concern, and the indexer now
carries a number of its own — which is the one action this release asks of anyone.

### ⚠️ The .NET indexer is `0.7.0`, and an index it is to write needs creating again

`schemas/msbuild.sigla` changed shape (below), so three composed schemas carry new
fingerprints:

| schema | `0.6.2` | `0.6.3` |
|---|---|---|
| `dotnet.sigla` | `0x4471c3f35a45b7da` | `0x29c029f2f24572e1` |
| `index.sigla` | `0x7de1003fb6ef1242` | `0xd248481478a1d45b` |
| `msbuild.sigla` | `0xfad0dcb5ca7f6cd9` | `0xe790b1b1f0aa7de8` |

`Boxops.Fjord.Indexer` states the first and the server checks it for equality at the
handshake, so the installed `0.6.2` is refused by a database created from this release's
schemas, and `0.7.0` is refused by a database that `0.6.2` created. The refusal names both
fingerprints, so the table above tells a stale client from one pointed at the wrong
database. An index `0.6.2` wrote still answers every query; what it cannot do is take
`0.7.0`'s facts, so to re-index a checkout, remove the database and let the new indexer
create it from this release's schemas:

```
curl -LO https://github.com/boxops-uk/fjord/releases/download/v0.6.3/Boxops.Fjord.Indexer.0.7.0.nupkg
dotnet tool install -g Boxops.Fjord.Indexer --version 0.7.0 --add-source .
./fjord --schema-path schemas schema compose schemas/dotnet.sigla > dotnet.composed.sigla
./fjord db rm code
fjord-indexer --sln /path/to/Some.slnx --schema dotnet.composed.sigla --at /tmp/fjord.sock//code
```

`dotnet tool update -g Boxops.Fjord.Indexer` does the same once `0.7.0` is on nuget.org.

**Only the indexer moves its minor.** It is the one of the six published artifacts that
embeds a fingerprint; `Boxops.Fjord.Client` takes the schema at run time and the crates read
it off whatever a caller supplies, so none of them is coupled to a schema moving, and they
stay with the workspace number. `scripts/check-versions.py` is now a required check: a
package whose fingerprint differs from the one its last published version carried (recorded
in `clients/dotnet/PUBLISHED.tsv`) must have moved its minor, and the install sample the book
prints must name the version that is actually published.

### A project is its file, and what MSBuild resolved lives beside it · `msbuild.ProjectEvaluated`

Indexing the projects of one solution into one database in separate runs could fail with a
conflict on `msbuild.Project`. The project's evaluated attributes — target framework, SDK,
output type, assembly name, root namespace, platform — were the value side of
`msbuild.Project`, so a run that merely discovered a project by glob wrote `nothing` for
each of them, and that is a claim that MSBuild resolved nothing, which collided with the
answer of the run that actually built it. `msbuild.Project` is now the project file and
nothing else; what MSBuild resolved lives in a new `msbuild.ProjectEvaluated`, keyed on the
project and written only by the run that evaluated it — **a query that read
`msbuild.Project`'s value joins through `ProjectEvaluated` now.** An uninformed observer
abstains rather than guessing, and the same rule stops one project describing a symbol in
`codemarkup.SymbolInfo` when another project in the run owns its source.

Two messages changed with it. A conflict the server refuses now names the predicate rather
than its numeric id, and the .NET fact writer no longer appends its own "while writing
<predicate>" clause to a server's refusal — a write is pipelined, so the predicate the
writer happened to be on was the wrong one. A script that grepped `PredicateId(` out of a
refusal will not find it.

### A symbol is named by its assembly · **re-index a project that sets `<AssemblyName>`**

Buildalyzer names a workspace project after its file and the symbol scheme names a symbol
after its compilation's assembly, so one method had two `src.Symbol` strings depending on
which side of a project reference the walk stood on — `nuget Fixture.B …` from the
referencing project, `nuget B …` from its own. Nothing failed; the cross-database join the
symbol exists for simply returned nothing, and a cross-project find-references was quietly
short. The loader now takes the name off the same MSBuild result `msbuild.ProjectEvaluated`
is right about, and the duplicate-assembly rule, which keys on that name, now also catches
two differently named project files compiling to one assembly — the second is left out,
named and counted, where before both were walked and neither was joinable. No schema moved,
so this is not a flag day, but an index of a project that sets `<AssemblyName>` carries the
old spelling until it is built again.

### The .NET indexer says which declarations carry an attribute · `codemarkup.Relation {kind = annotates}`

An attribute application's name binds to the attribute's *constructor*, and that is what
the span's cross-reference has always targeted — so `FactAttribute` had no incoming fact
anywhere in an index, and "everything marked `[Fact]`" was not a question it could answer.
The indexer now writes `codemarkup.Relation {from = <attribute class>, kind = annotates,
to = <declaration>}` and its `RelationOf` mirror for every attribute on every declaration
it writes — types, members, enum members, parameters, and the property a positional record
parameter synthesises — and gives an attribute class from a package the
`codemarkup.SymbolInfo` card a hover needs, since no name in the source binds to it. No
schema moved: the kind has been in `codemarkup.sigla` since the vocabulary was written.
An event, a type parameter, a return value, an auto-property's backing field and the two
global targets have no declaration row here, so an attribute on one is still a
cross-reference and nothing more.

### A dropped target is found from what actually built · **`--strict` may fail a repository it used to pass**

A `net8.0;net10.0` project whose `net8.0` design-time build failed still counted as built —
the other half compiled — so the missing framework reached nothing: not the log, not the
list of what was left out, not `--strict`, and the index was silently short a whole
compilation. The run now logs the project, the framework and MSBuild's own reason, and lists
it as `Proj.csproj (net8.0)` among what was left out. The declared target list is read from
MSBuild's *evaluated* `TargetFrameworks` on a result that built, so a list written as
`$(SomeProp)`, or inherited from a `Directory.Build.props`, compares correctly, and
case-insensitively, as MSBuild treats a framework moniker. A project the Roslyn workspace
refused — the one remaining way out of the index that `--strict` could not see — is reported
the same way. The loader's `--strict` line now reads "project(s) or target(s) were left out
of this index"; the exit code is unchanged.

### A literal can name its type · `bytes "00ff"`

Sigla has a tagged literal, `tag "body"`, where the tag is the type's own name: `bytes
"00ff"` is accepted beside `0x00ff` and means exactly the same thing. The tag is resolved
when the query is lowered, so the typechecker, the plan, the wire and the printer never learn
a second spelling exists, and printing either form still emits `0x00ff`; a later scalar
family adds a parser for its body, not grammar. A tag no family claims is a new
`lit/unknown-tag` diagnostic, with a suggestion when it is within an edit of one that exists;
a tag naming the wrong family for a field is an ordinary type error; and a field or a string
called `bytes` is unaffected, because the tag is an ordinary identifier until a string
follows it.

### A composite is comparable when every component is

A record or a union can be compared with `<`, `<=`, `>` and `>=`. The typechecker refused
any comparison not over an `int`, a `string` or `bytes`, on the grounds that a record has no
order somebody can mean — but the storage codec has always ordered a record field by field
in declaration order and a union by discriminant and then payload, and that order is the
one the key seeks on. The rule is now structural: a composite is comparable exactly when
every component is, and the one component that never is, is a reference, because a reference
would compare by which fact was written first, which moves on a rebuild. A comparison over a
composite is a range seek, not a filter. Every query that typechecked before still does;
the message on the still-refused reference case is reworded under the same
`reject/type-mismatch` code.

### `fjord serve` leaves nothing behind when it is stopped during startup

The server created its socket and wrote its readiness file before its `SIGINT`/`SIGTERM`
handlers existed, so a signal landing in the first milliseconds — an init system that gave
up, a harness that fired early — took the default disposition and killed the process
outright, leaving a socket nothing listens on and a readiness file announcing it. Measured at
56 stale sockets in 400 runs. The handlers are armed first, and the socket and the readiness
file exist only after them; a 60-run sweep across the same window afterwards left neither.
`Shutdown::Never` still installs no handler at all, and a guard holds it to that.

## 0.6.2 — 2026-09-30

**Ingest stopped decaying as the index grew.** Write throughput fell from 190k facts/s to
1.2k over 4M facts — a cliff rather than a slope, and it never recovered. Two Bloom filters
answer the one read the write path does per created fact, and neither was where it needed to
be: one was being re-read from disk in full on every probe, the other silently vanished on
the first reopen. Both fixed, both guarded, and the instrument that could have seen either
one now exists.

**Nothing on disk moved and no published crate changed an API.** The storage codec, the
format stamp and the wire protocol are `0.6.1`'s; a database written by that version reads
here, and `fjord-client`, `fjord-db`, `fjord-schema` and `fjord-wire` have exactly the
surface they had. A patch for that reason. What it does carry is one upgrade action, below.

### ⚠️ Rebuild an index built by an older version

The first of the two fixes is a **keyspace property, chosen when a keyspace is created and
stored with it**, and the backend does not consult a caller's options for a keyspace it has
already recovered. So upgrading the binary does not fix an index an older one built: it keeps
working and keeps being slow. Measured, on a database created before the fix and reopened by
a fixed binary: **18,805 bytes of filter block read per probe**, unchanged.

Rebuilding is the fix. Sealing an old index still helps *reads* — `finish` major-compacts
into the last level, whose filters are partitioned and were never affected.

The second fix needs nothing: it is the opener's choice on every open, so it reaches an
existing database as soon as this version runs.

### A table's filter block stays resident, instead of being re-read on every probe

Interning reads the `keys` tree once per created fact, for a key that is not there, and a
Bloom filter is what answers that. A filter block is partitioned only from level 3 down and
pinned only at level 0 — so at levels 1 and 2, the levels a *growing* index lives in, the
filter is one block covering the whole table, megabytes of it, that has to come through the
block cache on every probe.

It could not. The cache is sharded, so its admission ceiling is one shard —
`capacity / (cores * 4) * 0.8` — and a block heavier than that is **dropped on insert rather
than retained**. The whole filter was re-read and re-checksummed per probe: 89% of the
process in `pread` and xxh3, and 582 GB read against a 639 MB database.

Sizing the cache up is not the alternative, and this is the part worth keeping: the ceiling
is per shard and shards scale with cores, so a filter that fits on eight cores is refused on
sixty-four. A **bigger machine fails sooner and harder**, which is why this was reported from
a work environment and never seen on the bench box. The `keys` trees pin their filters at
every level instead. `entities` trees are left alone — read by fact id, always for a row that
is there, so a filter there would be paid on every insert and collected never.

**Latent upstream, not our fork.** Stock crates.io `fjall` 3.1.8, with neither our fork nor
Fjord in the picture, reproduces the same curve: 317k facts/s to 1,151.

At 4M facts: **1,218 facts/s before, 81,621 after.** Flat to 6M.

### The memtable filter is asked for on every open, rather than only at create

The other half of the same probe. A filter over the *active* memtable is worth ~11% on a
fresh database and **1.55×** on a reopened one — 139–151k facts/s against 90–96k, writing a
million facts into a million-fact database.

It is a runtime-only option, absent from the stored configuration on purpose, because it says
what a process does with a keyspace rather than what the keyspace is. That made it silently
losable: asking for it per keyspace held only in the process that *created* the trees, and
`serve` almost never creates the database it serves. Every open after the first ran without
it, for the life of the database, with nothing reporting the absence — so the normal path was
the slow one.

It is asked for at the database now, by keyspace name, on both the create and the recovery
path. The storage engine's pin moves to `967035d` for `Builder::memtable_filter_for`, which
mirrors the compaction-filter assigner already there for the same reason, and for
`Keyspace::memtable_filter_enabled` — an option this easy to lose silently is one a dependant
should be able to assert rather than assume.

### The write rung that measures a database being written *to*

Every write measurement this project had was either a fresh nine-thousand-fact database or a
single end-to-end figure, and every read measurement was on a sealed database — which is
immune to both of these by construction. So the one shape a real ingest has, the index
growing under the writer, was measured by nothing.

`cargo run --release -p fjord-ingest --example growth_ladder` writes one long stream into one
database and reports the rate per chunk, with the counters that say why a chunk was slower
than the one before it. `FROM` starts the key numbering above an existing database's, which
is the only way to measure a *reopened* one — and not being able to is why an option that
worked only at create looked like it worked.

## 0.6.1 — 2026-09-28

**The rest of the product is a download.** `0.6.0` shipped the binary and the book; the
schemas a producer writes against and the indexer that writes them were still reachable
only by cloning. Both are release assets now, attested and checksummed with everything
else. No code changed: the engine, the protocol and the on-disk format are `0.6.0`'s.

### Added

- **A release carries the schemas and the .NET indexer.** It carried the `fjord` binary
  and the book, which was everything needed to type nine facts by hand and nothing needed
  to index a repository. Both gaps were the same gap: the rest of the product was
  reachable only by cloning this repository.

  `fjord-schemas.tar.gz` is `schemas/` — every `.sigla` file shipped here. The binary
  embeds one, `schemas/demo.sigla`, for the sample, and deliberately not the set a
  producer writes against, so `create --schema ./schemas/dotnet.sigla` was a line only a
  checkout could run. The whole set travels together because an import resolves against
  the directory it sits in and `dotnet.sigla` reaches five others. Sorted, epoch-stamped
  and owner-stripped, so the published checksum is a property of the schemas rather than
  of the runner that packed them.

  `Boxops.Fjord.Indexer.<version>.nupkg` is the indexer as a `dotnet` tool —
  `dotnet tool install -g Boxops.Fjord.Indexer --add-source .`, then `fjord-indexer`,
  which is the name its usage text has always printed. **A tool and not a binary**, and
  that is a fact about the thing rather than a packaging preference: Buildalyzer runs
  MSBuild's design-time build out of process against assemblies that come from the SDK at
  run time, so a self-contained publish would still refuse to index anything on a machine
  without an SDK — an 80 MB binary that looks standalone and is not. Every machine that
  can index a .NET checkout has an SDK already.

  Both are staged in the job that owns the release directory, so both are covered by the
  same `SHA256SUMS` and the same SLSA provenance as the binaries. Pushing to nuget.org
  stays a person's step, for the reason the repository rules already give: a registry
  upload cannot be undone and a Release can.

### Changed

- **`index-repo.sh` takes a binary it did not build.** It ran `cargo build --release`
  unconditionally, so the script that demonstrates the product needed a Rust toolchain to
  show it working. `FJORD=./fjord` uses a downloaded one and `FJORD_SCHEMAS` names an
  unpacked `fjord-schemas.tar.gz`; with neither set it builds from the checkout exactly
  as before.

## 0.6.0 — 2026-09-28

**A sealed database stops carrying its write-ahead journal, and the book is an
application.** Those are the two halves: an artifact 28% smaller that opens in
milliseconds rather than seconds, and a documentation site with the engine compiled into
the page, so a demo is the lexer, the planner and the executor rather than a screenshot of
them.

**Nothing on disk moved, and no published crate changed an API.** The storage codec, the
format stamp and the wire protocol are untouched; `fjord-client`, `fjord-db`,
`fjord-schema` and `fjord-wire` have exactly the surface they had at `0.5.1`; and a
database written by that version reads here — the smaller artifact is what *sealing* now
produces, not a new shape. The minor is for the tool and the indexer: `fjord query`'s rows
have a different default format, `--format table` is gone, and a `.NET` index asks for
eight write streams rather than one. Each has its own entry below.

### A sealed database drops the write-ahead journal its tables already hold

A `Complete` database is immutable, so everything in its journal is also in its tables.
The journal was left behind anyway, and replayed into a memtable at every open for the
life of the artifact — costing the open and reporting a length twice the real one.
Flushing did not reclaim it: journal maintenance collects only *sealed* journals, and the
active one rotates on a size threshold, so a database small enough never to trip that
threshold carried its whole write history into every open it would ever serve.

`FjallDb::checkpoint` rolls the journal on demand and collects what the tables supersede,
and `finish` calls it after `flush_to_tables` and `compact` — never before, since a
journal is evicted only once every keyspace's tables have persisted past its last sequence
number. **And that is why `flush_to_tables` now flushes the metadata keyspace too.** It
holds the sequence reservations `allocate` writes, so it is very nearly always dirty at
seal, and one keyspace with a resident memtable and no tables is enough to stop the
reclaim entirely — a keyspace with no tables has persisted past nothing. Left out, sealing
rotated the journal and kept both halves. The fjall unit tests did not catch that, because
they use one keyspace and it is flushed; inspecting a real sealed artifact did.

Measured end to end on a 182,000-fact database: the 29 MB journal is gone and the sealed
artifact is 75.5 MB rather than 104.5 MB. Guarded by file count rather than by timing,
since the open-time win only shows at a size a unit test should not build — 3,105 ms
against 1.7 ms at 550,000 facts, from the investigation this came from.

### The book is one application, and the landing page runs the database

The pages were Markdown read by two parsers — `website/build.py` in Python, and a
TypeScript port of the same dialect in `web/` — with a smoke check comparing them page for
page, because a dialect that drifts between two parsers is a page that reads differently
depending on which copy you found. That bought a copy of the book needing no toolchain,
and cost a hand-written parser on each side plus a dialect that could only hold what both
had been taught. What publishes is `web/dist` and has been since the bundle took over, so
the generated site is deleted and the pages are now one MDX file each under
`web/src/content/`, compiled into the application: prose where prose is enough, and a
component where it is not.

Every anchor in the book is unchanged — `mdx/headings.mjs` computes them the way the
Markdown renderer did, and exports each page's list, which the search index reads rather
than parsing the pages a second time. `:::demo` and `:::note` are now `<Demo>` and
`<Callout>`, which can hold anything a page can. The smoke check keeps its comparison and
changes the oracle: every block a page's source writes against the blocks the built page
shows, which guards the same silent defect — a component mapping that goes missing renders
the children and drops the wrapper, and a table becomes six paragraphs that still read fine
— with no second parser to maintain for it.

**The root is a landing page rather than the Overview.** Its hero is a search box over a
real index — the C# client walked by Roslyn, sealed, served as a static file — running one
sigla query per keystroke against `codemarkup.SearchEntry`, whose key leads with the
lowercased name so a fuzzy pattern seeks rather than scans. Each result carries the kind,
the summary the source wrote, the use count and the declaration with the lines either side,
painted by the walker's own semantic runs. Under it, one question end to end: a cursor
arrives on a name, an editor opens a card, the query slides in, the engine seeks into the
index. Where there is room the seek splits — the plan beside the keyspace, so
`seek[target = r0.symbol]` sits next to the bytes that splice is made of. Seventeen rows
read out of 24,612.

The book itself went from 47,484 words to 18,795 without losing an invariant; those are the
design record and are preserved verbatim. Every ASCII diagram is HTML or SVG, wide tables
become cards on a phone, and client/server exchanges are sequence diagrams.
`crates/fjord-inspect` and `wasm` gain the reads the page needs: a trace and a keyspace
window over the loaded corpus, and a single-row reader for the window.

### The link gate is asked of fjord

Whether a link resolves is a question about a graph — does the page it names exist, does
that page declare the anchor — and this repository builds the database for that question.
`scripts/check-links.py` writes the book as facts against `scripts/docs.sigla`
(`doc.Page`, `doc.Anchor`, `doc.Link`) and asks two sigla queries with negation, replacing
the two regular expressions that were checks 1 and 2 of the drift gate.

Two things fell out of it. The facts come from **the site's own MDX parse**, so an anchor
the gate accepts is an anchor a reader can land on — the regex it replaced matched
`^#{1,6} ` without tracking code fences, so it invented eight anchors no page declares and
would have passed any link that named one. And the query does not care *which* page a link
names, so every citation of the book anywhere in the tree is checked rather than only the
ones spelling `invariants`: that found **twelve dead anchors** live in crate doc comments,
all fixed here.

### `fjord fact` spends an id · `fact`, `:id`

A row hands you `code.Decl#1` and there was nothing to spend it on. The protocol has
carried the question since v4 — `F` out, `f` back — and the client has used it to expand
references, but no command asked it directly. `fjord fact <db> <id>…` is that command, and
`:id` is the same question at the shell prompt.

A command rather than sigla syntax, deliberately. A query names a fact by its key, because
a key is the logical form the content hash is computed over and the one thing that survives
a rebuild; `ops-I4` calls ids descriptive, never identity. Asking at a prompt is a
different act from writing it down, and keeping the two apart is what stops an id reaching
a stored derivation.

### `fjord query`'s rows are sigla, and `--format table` is gone · **check any script that reads its output**

A table could not write a column until it had seen the widest cell in it, so it buffered
the whole result — a rendering that cannot start until the last row has arrived fails on
exactly the results worth paging. Every shape streams now. `--format sigla` is the new
default and writes rows in the language they were asked for in: a record is
`{field = value}`, a union the one-field record it is written as, bytes `0x…`, and every
family but a reference is text the lexer takes back (`--expand` closes that one). `json`,
`jsonl`, `raw` and `count` are unchanged. `fjord list` and `fjord describe` still default
to `table`, which is a listing rather than a result.

Two smaller surface changes come with it: an empty result writes nothing rather than a
header over a tally, which lets a query be piped into something that counts lines; and a
fact id prints as `code.Decl#1` rather than `#4:1`, which had exposed the snowflake's two
bit-fields in text a person reads.

### The indexer asks for eight write streams rather than one

`Writers` defaulted to 1 on a measurement that issue #31 correctly called confounded: four
writers cost ~10% and moved nothing because `queueing` was already near zero — but the walk
could not saturate one writer, so no writer count could have looked good. `0.5.1` answers
the interning probe from a Bloom filter over the active memtable and releases the journal
writer before the memtable apply, so those waits are mostly gone. Re-measured on 40
projects of dotnet/runtime's shared framework, `--jobs 8`, 361k facts: 28,287 facts/s at
one writer, 38,640 at four, 37,541 at eight — 1.37× where the same shape used to fall away.

**Eight is not chosen for being faster than four.** Medians of three put them 2.9% apart
against a 10% spread inside the four-writer group, so they are the same number, and eight
burns ~50% more summed writer time for it. It is chosen because the two ways to be wrong
are not symmetric: #31 records a denser corpus — 1.56M facts — where four writers left a
56.6s stall that eight cleared, and a default is for a caller who has measured nothing.
Not capped at the core count, as `Jobs` is: a writer is a *transport* ceiling and spends
its life waiting on another process, so how many cores this machine has says nothing about
how many streams that one absorbs. `--emit` still forces one writer, so the deterministic
block file is unaffected.

### The storage engine's pin follows the fork's ship branch

fjall `098bd1c` → `85f2ee5` → `953f458`, the last of those being the commit carrying the
`Database::checkpoint` the seal above needs; lsm-tree `c9aacb9` → `4ba4cfd`. The memtable
filter was a fixed 1 MiB whatever the memtable's budget — about right at the 64 MiB default
and wrong in both directions anywhere else; it now takes the budget and sizes from it. At
the default it
computes to exactly the blocks it used to hardcode, so nothing measured here moves. The pin
follows `ship` rather than `experiment/write-path`, and the manifest says why: the
experiment carries a flat-combining write pipeline that doubles throughput for single-row
writes and measures to nothing at the commit sizes this database uses — 519,521 facts/s
against 517,078 at a thousand facts a commit — and it is a lockless ring and a leader lease
with hours of soak time, so carrying it here would be risk bought with no return.

### The demos are stepped the way a debugger is

Three control bars had grown independently — the executor's transport, the isolated
automaton's own bar, and the hero's play button — with three sets of words for the same six
ideas and glyphs that were text in one and absent in another. They are one component, in a
debugger's vocabulary: `restart` goes to the top, `step` advances one transition, `step
over` runs the transitions inside a row and stops at the next one, `continue` runs until
something stops it, and `run to end` does not stop. A row is this machine's unit of work,
which is what makes it the thing `step over` steps over.

And a debugger's keys, which is most of what the pointer was costing: `→` and `←` step,
`Shift` with them steps over, `Home` and `End` are the ends, `Space` continues. Bound on
the panel rather than on the window, so a page carrying several demos arms the one a reader
is in — a key that moved a machine nobody was looking at would be worse than no key at all.

### Fixed

- **`fjord fact` on an id nothing holds printed a different id from the one that was
  typed.** `Found::Missing` rendered the raw predicate and sequence pair — `#4:999` — three
  lines above an arm that spells the same thing `code.Decl#999`, so the one message a
  person reads *because* they mistyped an id showed a form of id no row had ever handed
  them.

- **Three pages said `fjord write` was not built.** It reads JSONL over the ordinary write
  protocol and always has; what is missing is a *fast path*, so "bulk ingestion from files"
  is now "high-throughput file ingestion" and the command list gains `write`, `export` and
  `fact`. The book follows the binary elsewhere too: Concepts explains `Writable` before
  `Complete`, the query language reads a first query in three parts before listing every
  construct, Operations opens with a route for an operator, and Clients gains the read-only
  example.

- **Twelve citations in the crates named anchors that do not exist** —
  `storage.html#storage-codec-vs-transport-codec` for `…-versus-…`,
  `query-language.html#derived-facts` for a section called *Arithmetic*,
  `storage.html#factid-allocation-i11` for *Fact ids are snowflakes (I11)*, and
  `operations.html#6-wire-protocol--the-write-stream` for a section that moved to a page of
  its own three releases ago. Invisible to the old gate, which only ever checked citations
  of the invariant registry.

- **The site did not read on a phone.** Nine fixes, found by driving it at 390×844 rather
  than by measuring it: an editable schema with no indentation, because MDX takes two spaces
  off every line of a multi-line JSX template literal and no stylesheet was going to give
  them back; tree diagrams whose stems did not join, since a rail is one row's border and
  the next row's below it and a row gap is a gap in the line; bullets longer than their
  column losing their endings to a component whose label is one line and an ellipsis; code
  that wrapped and took its indentation with it; and `open in the playground` wrapping into
  two left-aligned lines that squeezed the description into two of its own. Each is pinned
  by a check verified to fail against the version it replaces, and `check-docs.py` now
  refuses an indented JSX literal so the first of them cannot land quietly again.

## 0.5.1 — 2026-09-19

**What `0.5.0` was meant to be.** That tag exists but was never released: its CI run failed
on a test and the release job was skipped, so no artifact was ever published. Everything in
the `0.5.0` entry below is in this, and the only difference is the fix that unblocked it.

### Fixed

- **A crash-atomicity test read an empty scratch directory as a half-built database.**
  `Catalog::create` renames the built instance out of its scratch and *then* drops the guard
  that removes it, so between those two lines a database is legitimately visible with an
  empty scratch beside it. `a_killed_create_leaves_nothing_or_a_whole_database` treated any
  surviving `.create-` directory as proof the kill landed mid-create, and a process killed
  in that window produced exactly the state it called a violation. It now counts only a
  scratch that still *holds* something, which is what mid-create looks like — the instance
  is built inside the scratch before it is moved out — so a genuinely half-built database
  still fires it.

  Nothing about the atomicity was at risk: the rename is atomic, and the separate checks
  that a visible database is `Writable` and complete are unchanged. The window is short and
  had never been hit before; this release roughly doubles write throughput, so a fixed kill
  delay started landing in it.

## 0.5.0 — 2026-09-13

**The storage engine is a fork.** fjall and lsm-tree are taken from
[boxops-uk/fjall](https://github.com/boxops-uk/fjall) and
[boxops-uk/lsm-tree](https://github.com/boxops-uk/lsm-tree), pinned by commit, for two
write-path changes that are proposed upstream and not released yet. Nothing published from
this repository depends on either — every crate on crates.io here is a client of the wire
protocol — so the fork is a build-time fact for the server and is inherited by no consumer.
The `[patch.crates-io]` section of the workspace manifest says what it is for and when it
goes.

**Nothing on disk moved.** The fork changes lock scope, adds an in-memory filter and
allocates sequence numbers in runs; none of that touches serialisation, so a `0.4.0`
database opens under this and vice versa. The wire protocol is unchanged at version 4. This
is a minor rather than a patch release because the storage layer underneath changed, which
is the thing this series uses a minor bump to say.

### Writes are roughly twice as fast under concurrency

Two million facts, eight concurrent writers, on an eight-core Linux box:

| writers | 0.4.0 | 0.5.0 |
|---|---|---|
| 1 | 164,199 | 198,712 |
| 4 | 239,086 | 418,973 |
| 8 | 243,632 | 517,078 |
| 32 | 233,574 | 488,769 |

The shape matters more than the height. `0.4.0` peaked at four writers and declined after —
adding writers made it worse. This climbs to eight and holds a plateau to sixty-four.
Inverting Amdahl, the share of a write spent in a database-wide critical section falls from
about 63% to about 29%.

Three changes, in the order they matter:

- **The journal writer is released before the memtable apply.** `WriteBatch::commit` held
  fjall's one database-wide mutex across the journal append *and* the memtable insert for
  every row in the batch — a serial region proportional to rows rather than bytes. The
  append must stay serial; the memtable inserts need not, since each keyspace's memtable
  takes its own lock.

- **A keyspace may put a Bloom filter on its active memtable.** Every sealed table had one;
  the memtable, which every point read consults first, did not — so interning's "is this key
  present?" paid a full descent through a 64 MiB skiplist to learn the answer is no, which
  during a load it always is. Enabled on the `keys` tree and deliberately not on `entities`:
  a filter is only worth its write cost to a tree whose reads miss, and `entities` is read by
  fact id for a row that is always there.

- **Interning stops hashing every key five times.** A created fact hashed its index key
  three to five times with SipHash across the stripe cache's two generations and a staged
  block's pending map; foldhash instead, which is randomly seeded per process, because those
  keys arrive from a peer. The lookup cache also reserves at its first insert rather than
  rehashing its way up from empty — a sealed database still reserves nothing, since a map
  that never takes a write never reserves.

### Ordering, and why it needed care

Releasing the journal lock early is unsafe on its own, silently. Visibility is a single
watermark, so a write may only advance it once every lower-numbered write has landed — an
ordering the mutex was providing by accident. Without something in its place a batch can
publish while an earlier one is still inserting, and a reader is handed a consistent-looking
snapshot with rows missing from it.

`lsm_tree::VisibleSeqno` now owns that rule: taking a sequence number hands back a guard, and
the watermark cannot reach it until the guard finishes. There is no method that skips the
queue, which is what caught a hole a fjall-only fix would have left — lsm-tree's own version
upgrades take sequence numbers too, from memtable rotation, ingest, and compaction on a
background thread. The guard finishes on drop, so an error path cannot leak a number and
freeze the watermark for the life of the process.

Twelve tests cover it, six on the gate and six through a real database, one per caller that
takes a sequence number. Each holds a batch inside the window between its journal append and
its memtable insert and runs another writer to completion beside it.

### Fixed

- **A conflict inside a union reported the wrong reason.** The fused write path interns
  nested references from inside `TupleEncoder::record` and `union`, whose closures had to
  return the codec's error — so an `ops-I5` same-key-different-value reject raised in there
  was flattened to `BadRecord`, telling a producer its fact was malformed rather than that
  the key was taken. The refusal was always correct; only the reason was wrong. Both
  encoder forms are now generic over the caller's error, as the decoder's already was.
  Present since `0.4.0`.

### Also

- `fjord-ingest`'s `examples/write_allocations` prints the write path, the read path beside
  it, what fusing the wire decode saves, and where the rest of the cost is, in one run.

## 0.4.0 — 2026-09-12

**Breaking: the exported store image is gone, and `fjord export` writes JSONL.** An
artifact exported by `0.3.0` cannot be read by this — regenerate it, which for the code
browser's corpus is `scripts/build-corpus.sh`. The wire protocol is unchanged at version 4:
both new frames are additive, so a client that neither sends nor receives them needs no
rebuild.

The round's shape: **one portable format instead of two**. JSON ingestion was half a design
— sync markers, a scanner, a block format nobody read — and the store image beside it was a
workaround for the browser that had become a second thing to document and test. Both are
replaced by JSONL, which `fjord write` reads, `fjord export` writes, the browser loads, and
which round-trips to the identity it started from.

Getting there found three defects, and each of them had gone unseen for the same reason: a
guard whose fixture could not express the fault. A `bytes` field was being silently
corrupted between the writer and the reader; an over-long key panicked a write worker and
took the database out of service; and twenty kilobytes of nested references on a socket
aborted the server process. The coverage that replaced those guards is a fixture naming
every constructor the language has, a property at 2,048 cases, and the round trip running
in CI over the real corpus.


### JSONL is the portable format, and the store image is gone

`fjord export` writes the grammar `fjord write` reads, so an export can be written back —
and the round trip comes out with the identity it started with, which is what a portable
format has to be able to claim. There is one format to document, test and explain rather
than two, and a reader for it is `json.loads` per line.

The walk emits **targets first, depth first**, because storage groups by predicate and
that is not dependency order: a reference has to name a line already gone past, which is
the reader's rule whether the writer is a person or the exporter. References cannot cycle
— a key's bytes do not exist until its targets have ids — so it needs no cycle check.

`--compact` groups a predicate's facts into one run, the predicates still ordered by what
they reference. It is the cheaper export — one group resident, no dependency walk — at
**2.5 s and 299 MB against 6.0 s and 364 MB** on 550,000 facts. The file is the same size
either way; the default keeps a fact's targets in the lines above it, which is the order a
person reads.

**The browser reads it too, and `fjord export --format image` is gone with it.** Nothing
compiled to WebAssembly can intern a fact, and a file whose references only name earlier
lines does not need interning — it needs counting, a sequence per predicate handed out as
the lines go by. `fjord_store_mem::dump` keeps the walk and loses the format;
`fjord_inspect::jsonl` is what the page loads through.

Measured rather than assumed: on the code browser's corpus, 3.46 MB of JSONL against about
1 MB of image, about the same gzipped, and ~175 ms to load against ~60 ms — a parse and a
key encode the image skipped. Paid once per load, for a format anybody can read.

`fjord_schema::refs` lifts the strongly-connected-component ordering out of `fingerprint`,
which already needed "every component after the components it reaches" and had Tarjan's for
it. `identity::over` and `export::write_to` are the same cut: `ops-I4` is about content and
not about where it is kept, and writing a format is not opening a store.

### A `bytes` field survived the round trip only by not being tested

**`fjord write` decoded base64 where `fjord export` writes hex.** The two alphabets
overlap, so a hex string decoded without complaint into three-quarters of the wrong bytes:
each round trip grew the payload 1.5× and moved the database's identity, and nothing said
so. Hex on both sides now — and hex rather than base64 on purpose, because the narrow
alphabet is what makes the opposite mistake loud. `AP8Qpw==` is refused on the line it is
on; `00ff10a7` read as base64 never was.

The guard could not see it: the fixture schema declared `string`, `int` and a reference, so
the round trip was asserting over facts that could not express the fault. What replaced it
is a fixture naming **every constructor the language has** — a bare `int` and `bytes` key, a
record inside a record, a union in a key and on the value side, alternatives with an empty
payload and with a scalar, a record and a reference, a predicate that names itself, a pair
that name each other — with the scalars at their edges: `i64::MIN` and `i64::MAX`, the empty
string, the empty byte string, a NUL inside a string, and a string of JSON's own
metacharacters.

Beside it, a property at **2,048 cases** over generated schemas and documents, in-process
against the real reader, writer and identity function; and a second at 16 through the binary,
a socket and fjall. The generator only points references backwards, so predicate order was
already dependency order and the export's walk was unreachable by it — renaming the *i*th
predicate to `Z{n-1-i}` inverts the ids and reaches it.

**And the round trip now runs on the artifact that ships.** `scripts/build-corpus.sh` writes
its own export back into a database and compares the content identity, and CI builds the
corpus — so 24,612 facts a compiler wrote, unions carrying references, predicates that name
each other and a `bytes` payload go through the format on every run.

### Two inputs that panicked now answer

**No input to this program should panic.** A fatal error is fine; a deliberate one, with a
message. Two were not.

**A key longer than the store can hold.** The backend keeps a key's length in a `u16` and
answers an over-long one with an `assert!`. One long path in an index or one long line in a
JSONL file reached it, the panic took a write worker, and the poisoned merge lock behind it
failed the *next* valid write too — the database out of service until somebody restarted the
server. `encode_key` refuses at `MAX_KEY_BYTES` now, which is the engine's 65,535 less the
four-byte predicate tag the store writes in front. That is the one place every producer of a
key passes through, so the write funnel, the model store and both readers get it at once.
`IngestError::Codec` carries the codec's own sentence rather than replacing it with a guess
about types, which is where an over-long key used to land.

**A chain of nested references.** Decoding follows a peer's nesting with the decoder's own
recursion, and a schema whose reference graph cycles — `Node { parent : Node }`, or
`csharp.Class` and `Interface`, which is every shipped index — puts the depth in the
sender's hands. **Twenty kilobytes on a socket aborted the server process.** Bounded at 64,
the number the identity walk already uses for the same shape at rest, and bounded on the
encode side too so a producer is told by its own library instead of overflowing its own
stack. Real data is nowhere near it: the corpus re-indexes to the identity it had.

The rest of the write path was swept rather than assumed — deeply nested JSON, a
200,000-key object, duplicate keys, a megabyte-long local id, invalid UTF-8, a float and an
integer past `i64::MAX` where an int is declared, a schema nested 5,000 deep. Every one is a
refusal that names the file, the line and the field.

### `fjord shell` opens without a database

The first thing anyone asks a server is which databases it has, and that was the one
question the shell could not be opened to ask.

    $ fjord --data-dir ./db shell
    fjord shell — the catalogue on ./db/fjord.sock
      2 virtual predicate(s) · `:list` for the databases, `:connect <db>` to read one
    catalogue> X where fjord.db.List X

Half of it already existed. A session naming no database has always handshaked — against
the catalogue schema, whose fingerprint the registry hands it — and then `query` refused it
with "name one at startup". The server was disagreeing with what it had just told the
client.

**What a query needs is a schema and a store, and a `Database` is only one way of having
both.** `prepare` and `over` wanted a schema all along and now take one;
`catalogue::Nothing` is the floor under a control session — a `FactStore` that scans nothing
and points to nothing, which is the honest answer to what facts such a session's database
holds.

A write still answers `UnknownDatabase`; there is nowhere to put a fact. A query naming a
stored predicate is now refused **for what it is** — `src.File` is not a predicate of the
catalogue — where "name a database at startup" described the session when the thing the
person got wrong was the query.

### The executor can filter on a field of a fact's value

Groundwork, not yet reachable from sigla. A `ValueTest` is a `FieldPath` and a
`ResidualOp`: the same comparison a key residual makes, over the value's bytes rather than
the key's, because a value is encoded the way a key is. That brought the whole comparison
vocabulary with it, union tag tests included — which is the one that matters most, since
the fields worth filtering on a symbol card are its kinds.

**It is a filter and can never be a seek.** A value is not in the key, so nothing here
narrows a scan: every row the seek and the key residuals let through is a candidate, and
this decides it afterwards at a point read apiece — including for rows it rejects, which is
the cost a projection never pays. Running last keeps that off every row something cheaper
would have dropped, and `Source::Fetch` gets them free because reaching the key already read
the entity. One read however many tests.

**No existing plan's fingerprint moved.** Writing an empty list into the plan encoding would
have changed every plan's hash — and a fingerprint that moves refuses every cursor in flight
against it. Paying that for queries that ask about keys alone and mean exactly what they
meant before is the wrong trade, so the field is omitted when empty; it stays injective
because everything before it carries its own length.

`I6`'s key-only path is untouched and its guard still says so. `flatten` still reports
`nyi/value-match`, and making it build these is the next piece.

### The .NET indexer learns its shapes from the server

A run that connects now asks. `Connect` opens one session asserting nothing, calls
`SchemaTypes`, renumbers the answer into this client's ids, and opens every writer with
that — so a schema edit no longer refuses the indexer at the handshake, and no longer
needs a client rebuild. It prints what it learned:

    schema learned from the server: 65 predicate(s), 4471c3f35a45b7da

**Renumbered, because a reference carries an id and an id belongs to a numbering.**
`src.File` is predicate 0 in this client's list and 56 in the server's, and both are
right — a block header carries the predicate's *name*, which is what the two sides share.
`DotnetIndex.From` rewrites every `Fact` inside a key to the position this client keeps
that predicate at; without it a nested reference would resolve to a different predicate
entirely. Predicates the server serves and this client does not write — the virtuals
among them — are left out, because a client may declare only what it writes.

**The hand-written type tree is still there, and is now checked rather than trusted.**
It could not simply be deleted: `--dry-run` encodes facts and connects to nothing, and
several tests encode with no server at all, so the client needs shapes offline. What
changed is that the declaration can no longer go stale silently —
`The_renumbered_wire_schema_is_the_hand_written_one` compares what the server says
against what the client states, predicate for predicate, field for field and reference
for reference, and fails naming the predicate that moved. A run with a connection uses
the server's answer regardless of what the declaration says.

Deleting the declaration outright needs an offline source of types — descriptors emitted
to a file by the CLI, cached and loaded by the client — which is the "may a fetched
schema be cached" question the design left open.

### `fjord write` takes JSONL, and the file-splitting design is gone

**The simple way in, and deliberately not the fast one.** One JSON object per line:

    {"id": "1", "predicate": "src.File", "fact": "store/keys.py"}
    {"id": 2, "predicate": "src.Decl", "fact": {"file": "1", "name": "put", "line": 12}}
    {"predicate": "src.Digest", "fact": {"file": "1"}, "value": {"sha256": "…"}}

`id` names a fact **within the file** and nothing else — not the id the database will give
it, and re-reading into a fresh database renumbers everything. That costs nothing:
`ops-I4`'s content identity is a multiset hash over each fact's *logical* form, so a
renumbered copy of a database is the same database.

A reference carries the id of a fact written **earlier in the file**, and a forward
reference is refused rather than held over. Refusing is what makes a reader one forward
pass: nothing is buffered waiting for a target, and a cycle cannot be expressed. Every
refusal names the file, the line and the field — `bad.jsonl:3: fact.file: `d` is a
`demo.Decl`, and a `demo.File` is declared here`.

This is not the path an indexer should take. A producer writing at volume speaks the wire
protocol through a client library, where a fact is encoded once and a block carries
hundreds; this is for a person or an agent writing a few facts by hand.

**What went with it is the file-splitting design.** `find_sync`, `find_block` and `Scan`
are deleted — 133 lines of scanner, 215 lines of tests for it, and the module doc arguing
about false candidates and crafted checksums inside blobs. None of it had a production
caller. It also takes with it a question the design could never answer: a damaged block
and a false candidate are the same bytes to a scan, so resuming past one means resuming
past the other, and a corruption `decode_block` would have reported becomes a file that
quietly holds fewer facts.

**The sync marker stays**, because it is on the wire: every `CopyData` payload carries one
and two client implementations write it. It is a check rather than an index now —
`decode_header` refuses bytes that do not begin with it — and a run of blocks is walked by
the lengths the headers declare, which is exact where a scan was a guess.

### A write can say what each fact was called · `I`/`i`

`OPEN_WRITE_IDS` opens a write stream that reports the ids it minted, in an `IDS` frame
just before the completion — `QUERY_PROFILE`/`PROFILE`'s shape exactly, and additive for
the same reason: a client that opens with `W` neither sends `I` nor receives `i`, so no
protocol bump and an indexer writing millions of facts pays nothing.

**What it is for is a client interning a little of it itself.** A reference on the way in
may be the whole target fact, which is what lets a producer keep no book of what it has
sent. That is right until one target is referenced ten thousand times and the producer is
re-sending the same bytes to be looked up and thrown away each time. Knowing the id lets it
send that target once and reference it by id thereafter.

The ids are the **top-level** facts in the order they were sent; a nested target is
referenced rather than ingested in its own right and does not appear. A deduplicated fact
still has one — the id it already had, which is the answer a caller caching it wants.
`intern_block` was already collecting all of this and the server was discarding it.

`fjord write` uses it, and the effect is measurable: 25,000 declarations referencing one
file, across three batches, report **9,999** deduplications rather than 25,000. The first
batch inlines the target because it has no id yet; the rest reference it by id and
deduplicate nothing.

### A client can ask what shape a predicate is · `Y`/`y`

**The encoding existed, both ends implemented it, and nothing asked the question it
answered.** `fjord schema compose` (0.2.0) solved *resolution* — imports inlined, so a server
needs none of the caller's filesystem. It did not solve *shape*: the transport codec sends no
field names, no type markers and no record arities, so a fact's values go on the wire
**positionally against the predicate's declared type**, and a record's field order is part of
its encoding. A client therefore needed each predicate's type tree before it could write a
byte, and a composed schema is sigla source, which a client without a parser cannot read.

Two new frames answer it. `Y` asks; `y` replies with every predicate this session can name —
its id, its fully-qualified name, whether it is virtual, its key as a descriptor and its value
as an optional one. `SCHEMA`/`h` still answers source and still should: a person diffing two
schemas wants sigla, not a tag tree.

**It is small because the descriptor was already the answer, pointed the other way.**
`fjord-wire`'s `Desc` is the same cases as a predicate's type with record fields and union
alternatives carrying their names as text, and it is already sent once per query stream as `T`
because a query's head is a record no predicate declares. The .NET client already decoded it.
So the format was designed, the encoder built, and a second implementation of the decoder
shipped and exercised on every query — what was missing is only that a descriptor was
available for a query's *rows* and not for a predicate's *key*.

`Connection::served_types` is the Rust side; `FjordConnection.SchemaTypes` is the .NET side and
returns a `FjordSchema`, so everything downstream of it works unchanged. A producer's shape is
now: connect asserting nothing, ask, and write against the answer.

**No protocol bump.** A client that has never heard of these neither sends `Y` nor receives
`y`, which is what additive has to mean if the version is to stay where it is.

**What it is for is deleting client code.** `Boxops.Fjord.Indexer/DotnetIndex.cs` restates
`schemas/dotnet.sigla`'s 65 predicates in 233 `FjordType.` constructions across 1,104 lines,
and `Blocks.cs` keeps a predicate id table in step beside it by hand. A new test asserts the
derived schema agrees with that transcription predicate for predicate and field for field, so
the transcription can now go — which is a separate change, and the reason this one lands
first.

**A schema edit stops being a client rebuild**, which is the point. A client that derives its
types and builds records **by field name** does not care that a schema reordered its fields or
added one it does not write. What it cannot derive is whether its own *program* was written
for this version, and the protocol already carries that question separately: a startup frame's
per-predicate claims are subset containment, and a producer that wants the early refusal can
still make one.

**Two things the reply makes visible that a hand-written schema cannot.** Virtual predicates
are included and *marked* — a schema written by hand describes only what its author writes to,
so it has no row for `fjord.db.List` and no way to know a write naming one would be refused.
And a reference's id is the *server's* numbering: predicates arrive in id order so a schema
learned this way has positions matching, but a client comparing a derived schema against a
hand-written one has to resolve both sides' references to names first. `src.File` is predicate
0 in the .NET client's own list and 56 in the server's, and both are right.

## 0.3.0 — 2026-09-10

**Breaking on the wire: `codemarkup.SymbolInfo` gained three fields, so the schema
fingerprint moved.** A client built against `0.2.0` is refused at the handshake and a database
written by it is keyed against a schema this does not serve. Rebuild the clients and recreate
the indexes; `0.x` promises no format stability across minor versions.

The round's shape: a **code browser over a real index**, answering in the page through the same
executor the playground uses — which took a way for a database to travel to somewhere that
cannot write facts (`fjord export`, and a store image), the browser's per-token questions
answered in Rust rather than across a JSON boundary, and three defects in the indexer that
produced plausible-looking output rather than failing. Then a **black-box pass over the
command-line tool** by someone with the binary and no documentation: two of what it found were
defects that answered wrongly rather than failing — a refused delete that exited 0, and an
empty schema that built a database against the directory and was refused over the socket.

### `codemarkup.SymbolInfo` describes a symbol this index does not declare · **rebuild your clients, recreate your databases**

`SymbolInfo` is keyed `{symbol}` and nothing else, which is what lets it answer for
`System.IDisposable`: `Definition` is keyed `{symbol, file}` and cannot, because there is no
file to key it by. A producer that meets a reference to something outside its compilation
still has the compiler's answer for it, so `qualified`, `package` and `kind` join `signature`,
`doc` and `modifiers` in the value.

They are **appended**. A record's field order is its encoding order, so a field added anywhere
else renumbers every one after it for no reason a reader of the schema would see. `qualified`
and `kind` restate `Definition`'s rather than joining to them, for the reason the predicate
exists: the join has no row on the side that needs it most, and a signature says what a thing
is *called*, not what it *is*.

### A code browser over a real index, beside the playground

The demo database is twelve facts written in Rust. This is the other kind — a C# checkout
walked by Roslyn, twenty thousand rows against `schemas/dotnet.sigla`, answering in the page
through the same executor. A file tree, source with the compiler's own highlighting, an
outline, find-references, prefix search, and clicking a name to follow it.

It is built out of the design system rather than beside it: `CodeBlock` takes the decoded runs
through its `tokenizer` prop, so Roslyn's classifier drives an Astryx syntax theme and no
regular expression's idea of C# gets between them. Where you are — the file, the directory, the
symbol a pane is about, the byte a jump landed on — **is the URL** rather than React state
mirrored into it, so Back undoes a jump, a reload stays put, and a deep link arrives with its
path already open. The search term deliberately stays out: a filter is not a place, and a
history entry per keystroke is a Back button that walks a word backwards.

It sits in the reading order beside the playground because the two are the same claim asked
twice — the engine answering for a query, and the engine answering for a repository.

### `fjord export` writes a store image, and a page reads one

Nothing compiled to WebAssembly can intern a fact: `fjord-ingest` depends on the fjall backend
by name, because interning claims ids durably and writes through a batch. So a corpus cannot be
assembled in a page — and does not need to be. Ids are assigned once, and a database indexed
offline already holds the answer; what travels is the answer.

`fjord_store_mem::dump` is the model store's own shape written down — predicate, key, sequence,
value, one record each, writer and reader in one file so the format is stated once. `fjord
export` writes it from a real database, scanning **one reader** so an image cannot hold rows
from two states, and keyed against the **embedded** schema for the reason `finish` refuses a
passed one: a predicate is looked up by position, so any other schema records every row under
whatever type sits there, silently. `fjord_inspect::corpus` reads it back, and the fingerprint
check is the point rather than a formality — a mismatch names both numbers and leaves nothing
loaded.

`MemStore` gains a cheap `Clone`: `Executor::new` takes its store by value, and both maps sit
behind an `Arc`, so a query costs two refcount bumps instead of a deep copy of twenty thousand
rows. Measured on `Boxops.Fjord.Client` — 12 files, 2,536 lines: 20,817 rows, 910,284 bytes,
224,443 gzipped.

### The code browser's questions are answered in Rust, and the boundary is typed

A browser does per-token work on every line it draws, and answering it with a JSON string means
parsing a document to reach numbers the engine already had. `fjord_inspect::codeview` moves
that work behind the boundary: `decode_styles` turns a `src.FileLineStyles` payload into flat
runs — resolving `roslyn-lsp-1`'s per-line deltas, and reading `scip-syntax-1`'s absolute
starts as the absolute starts they are, which is the one mistake that produces plausible-looking
output — and the questions a browser asks on top of it: a directory's children, a file's blob,
its outline, its cross-references local and global, a symbol's definitions, uses and card, and
a prefix search.

A run carries its **legend index, not a class name**: the schema defines nothing about the
payload's meaning, so mapping index to colour is the page's, a table lookup rather than
decoding. Runs come back as a `Uint32Array`, four numbers each — one allocation instead of one
per run — and a file's cross-references as two `Int32Array`s read once and memoised, because a
getter returning a `Vec` copies it out of linear memory on every read.

Measured against the real corpus through the built module: load 72 ms, open a 790-line file
9 ms, draw a 50-line window with 263 runs 0.57 ms, outline 1.2 ms, find-references 0.44 ms,
prefix search 0.64 ms.

### The .NET indexer never wrote `style-encoding`, so `--styles` drew plain · **re-index anything built with `--styles`**

`SemanticTokens.Encoding` is documented as what `config.Setting {dimension = "style-encoding"}`
carries, and the .NET indexer never wrote it — only `scip2fjord` did. The schema says an
unrecognised encoding renders plain, so `--styles` produced highlighting no consumer could
identify and every file drew uncoloured, exactly as though no highlighter had run.

The constant was asserted only against its own value, which is a test that passes whether or
not anything writes it. It is written when styles are, refused when they are not, and both
directions have a test.

### A reference assembly's doc comments are a separate file, and Roslyn does not go looking

`GetDocumentationCommentXml` answers a metadata symbol through the reference's
`DocumentationProvider`, and a `PortableExecutableReference` built without one has
`DocumentationProvider.Default` — which answers nothing, for every symbol, silently. The XML
ships beside the assembly in the targeting pack, so this is a matter of pointing at it.

Descriptions are deduplicated by SCIP id rather than by `ISymbol`: `IReadOnlyList<FjordFact>`
and `IReadOnlyList<byte>` are two symbols and one id, and offering ingest one key with two
values is refused by `ops-I4` part-way through the write stream.

### The index root is the repository, and a directory is a prefix of a path · **re-index**

`src.File` is relative to the index root, so "what is directly under `clients/dotnet/`" is a
prefix seek on the leading field of the key, cut at its next `/`. A tree that opens one level at
a time asks once per level, which is what keeps a browser over a million-file index from
reading a million paths to draw twelve rows.

Indexed the old way every `src.File` is a bare filename and a checkout looks one folder deep,
which is why this is a re-index rather than a rendering change.

### The build layer carries a project file's text

A `.csproj`'s text says what somebody wrote; `msbuild` says what the build made of it — the
framework a `<TargetFramework>` resolved to, the version a floating `<PackageReference>` landed
on, the graph edges a path string only implies. A viewer showing one without the other shows
half the file, and the walk only read text for documents Roslyn compiles, so opening a project
file showed a file with no lines.

It renders plain: this producer has no XML classifier, and inventing one here would be a second
highlighter to keep in step with nothing.

### The browser's checks are built in CI, and had never run

`web/public/corpus/` is not in the tree — a binary in git is a binary somebody has to trust —
and no job built one, so `site` reached the first code-browser check in `web/smoke.mjs` and
timed out waiting for a listing of an index nobody had made. Four checks that read as coverage
were reporting on nothing.

`test` is the one job that already has both halves of what building a corpus costs: the .NET
SDK it installs for the indexer suite, and the release `fjord` it builds for the same reason.
It builds the corpus there and uploads it; `site` downloads it into the path the page fetches
from, and waits on `test` now. The two no longer overlap, which is a real cost, and it buys
those checks the only thing that makes them checks. Indexing the client takes about forty
seconds.

The pair is named for what it is. Naming the files after the world the index is written into
put the composed schema under a filename this tree retired along with the schema that owned
it — which `scripts/check-docs.py` holds in `RETIRED_NAMES` precisely so the collision fails a
gate rather than quietly misleading a reader into placing a generated file as a deleted one.
They are `corpus.fjmem` and `corpus.sigla`.

### `db rm` refusing to delete is a failure · **check any script that runs it**

Without `--yes` the tool printed `refusing to delete …`, deleted nothing, and exited **0**, so
`fjord db rm x && echo gone` printed `gone` over a database that was still there. The sentence
was never the part a script reads. It is now a `CliError` like every other refusal and exits 1,
and the message says what to pass.

The flag's own help was wrong in the other direction: it said "Do not ask", and the command has
never asked. It never prompts, `--yes` is required every time, and the help says so.

### A schema declaring no predicates is refused at both doors, not one

An empty entry file — or one that is nothing but comments — resolves, lowers and fingerprints
perfectly well. `create` took it against the store directory and refused it over the socket,
so the same command with the same file gave two answers depending on whether a server was
listening.

The server was checking the wrong thing: an empty `schema` **request field**, which is what a
client sending no schema at all looks like, and which a legitimately empty schema is
indistinguishable from. The rule now lives in `Catalog::create`, which both doors go through,
and is about what the schema *declares* — so the refusal, and its wording, are the same either
way. `fjord schema check` warns about it one step earlier, where a resolution that brought back
nothing otherwise reads as a success.

### `fjord list` and `fjord describe` create nothing

Both opened the store root the way a writer does, so `fjord list` against a fresh `--data-dir`
answered "no databases" and left the directory behind to prove it had been asked — under
`$XDG_DATA_HOME` by default, where a mistyped path leaves a directory nobody looks in again.
Reading takes no ownership (`ops-I7`) and now takes no filesystem either: a root that does not
exist holds no databases and stays not existing. The commands that write still make it.

### A stopped server takes its socket and its readiness file with it

`SIGTERM` is how an init system stops a process and its default action is to die, so both files
outlived the server that published them. A stale socket was merely untidy — a client that finds
one is refused by the connect and reads it as "no server" — but a readiness file exists to be
believed, and a health check that reads it and nothing else reported a server that was gone.

`SIGINT` and `SIGTERM` are handled now, and stopping drops the listener that owns both files.
`SIGKILL` still leaves them, which is why the stale-socket reading stays.

Signal handling is an argument rather than something the server crate does on its own:
`tokio::signal` replaces a disposition process-wide, and two test harnesses embed `serve_on`,
so installing handlers unasked would take Ctrl-C away from `cargo test`. `fjord serve` passes
`Shutdown::OnSignal`; a caller composing a server into a process it does not own passes
`Shutdown::Never`.

### `--help` is written for someone who has only the binary

Every doc comment in the command tree is rendered into a terminal by clap, and they had been
written as rustdoc: Markdown emphasis, rustdoc links like ``[`crate::config`]``, invariant
labels like `ops-I10`, a relative path to `PLAN.md`, and internal type names. None of it
resolves to anything for the person reading it, which is the only person who sees it.

The tree is product copy now, and a guard renders `-h` and `--help` for every command and
refuses those markers by name, so a design note added to that file fails a test instead of
reaching a release. Two more guards came with it: every argument must say what it is — several
positionals printed as a bare `<NAME>` — and the root help must keep the line naming the
documentation and the one naming the gap where an import command would be, which is what a new
user goes looking for first.

### `fjord export` and `fjord describe` each say what they do

`Export` arrived carrying `Describe`'s summary line, so `fjord export --help` said "Show a
database's metadata and schema" and `fjord describe --help` said nothing at all. Both are their
own now, and `export`'s help states up front that it reads the store directly and needs a data
directory no server is holding — which was otherwise discovered by hitting the refusal.

### A `./fjord.json` that fails says where it came from

The file is read because it is in the working directory, which is deliberate and documented,
but a broken one stopped an ordinary `fjord list` with a failure naming a file that is nowhere
on the command line. The refusal now accounts for itself and names `--config` as the way to
choose another. One the caller *named* is unchanged: nobody needs telling where that came from.

## 0.2.0 — 2026-09-06

**Breaking on both sides of the wire, and on disk.** The protocol is 4, the shipped schemas
are a new set, and several entity identities moved — so a client built against 0.1.0 is
refused at the handshake, and a database written by 0.1.0 is not one this reads. Rebuild the
clients and recreate the indexes; there is no migration and the series does not promise one.

The round's shape: `schemas/code.sigla` is replaced by a composable set — a shared source
layer, a UI surface, the project graph, the package layer, two language layers and the
composite that imports them — and the indexer that writes it is told what to index rather
than guessing, and creates the databases it writes to. Four query defects are fixed, two of
which answered *wrong rows* rather than failing. `fjord-viewer` and the Glean comparison are
retired.

### `--exclude` is deleted, having done nothing since `--syntax-only` went

The flag was parsed and never read. Its implementation lived inside the syntax-only
file-discovery walk and went with it when that was deleted, leaving the option, its parse
arm and a doc paragraph describing behaviour the tool no longer had — so
`--exclude src/tests` silently indexed `src/tests`.

**It is not coming back in that form.** The walk indexes what a design-time build says a
project compiles; dropping a subtree from that would index a program different from the one
that builds, which is the thing this indexer refuses to do everywhere else. A corpus
decision belongs in what you point it at — name the solutions or projects you want with
`--sln` and `--project`.

`bench/FINDINGS.md` §16 and §17 record measurements taken with it while it worked; those
figures stand as history, and the register is closed until a 1.0 pass either way.

### The indexer is told what to index · **change your invocations**

`--source` is deleted. Name what to index with `--sln` and `--project`, both repeatable and
unioned into one index:

    fjord-indexer --sln ~/src/Repo/Repo.slnx --project ~/src/Repo/tools/Gen.csproj \
        --root ~/src/Repo --at /run/fjord.sock//code

**It used to guess.** A directory was searched for the first `.slnx`, then `.sln`, then
`.csproj` by ordinal sort, and a repository with two solutions got whichever sorted first
without saying so: `ShareX.ImageEditor.sln` beside `ShareX.sln` indexed **three of thirteen
projects and exited 0 under `--strict`**, because "the index is complete" could only ever
mean "complete for the entry point I chose". Two of twelve repositories in a compatibility
sweep also kept their solution below the top directory and could not be indexed at all.

`--root` is one value — every `src.File` is a path relative to it, and
`config.Setting {dimension = "index-root"}` records which — so with more than one input it
must be given rather than guessed. Two roots mean two databases, which is a second run.
Solution membership is per solution, so a project two of them list is named by both.

### The indexer creates the databases it writes to · `--schema`

A checkout compiling for several frameworks is several databases, `<name>#<tfm>`, and the
names are not known until the design-time build has run. Discovering them ahead of time
meant `--list-frameworks` — a full load of the whole solution — and a 213-project
repository spent **482 seconds** on it before failing with `UnknownDatabase`, having
computed the very names it needed a moment earlier.

Pass `--schema` a composed schema and the run creates what it does not find:

    fjord --schema-path ./schemas schema compose ./schemas/dotnet.sigla > /tmp/dotnet.sigla
    fjord-indexer --sln ~/src/Repo/Repo.slnx --schema /tmp/dotnet.sigla --at …//code

Optional and additive: without it a missing database is the error it always was. Bake the
schema per run and never commit it — it is derived from the files beside it, so a copy in a
repository is the one that goes stale quietly.

### `fjord schema compose` prints a schema with its imports inlined

The two steps `create` already took, named so a caller who is not `create` can take them.
What comes back carries no `import`, so it needs no search path to be read again — which is
what lets a client that ships a known schema hand it to a server it cannot share a
filesystem with. Following an import is resolution, and neither a client without a parser
nor a server without the caller's filesystem can do it.

### `create` refuses a schema that declares what a server answers

A database declaring `fjord.db.List` composed to two of them when served and could not be
opened — and `create` wrote the artifact first and discovered that second, leaving a
database no listing could explain. The check now runs before anything is written, beside
the schema round-trip check already there, and names the predicate.

Reachable from outside: `SCHEMA` answers with the schema being *served*, virtuals included,
so a client that asked a database what it held and handed the answer back walked into it.

### The .NET client reads a page at a time, counts without rows, and manages databases

`Rows(sigla, pageSize)` is a lazy `IEnumerable`, so `Take(n)` costs one page rather than the
whole result; `Page` is the exchange under it and `CountRows` asks for a total with no row
encoded. Disposing an enumerator early sends `CANCEL` and drains to `Complete`, which is
what makes stopping early safe on a socket every stream shares. `CreateDatabase`,
`SchemaSource` and `ConnectUnbound` cover the lifecycle frames the protocol has always
carried and this client did not implement.

**The defect behind it**: an indexer was OOM-killed at 20.6 GB after its walk had finished,
while printing five rows. One smoke query asked for the whole line table of every file a
definition was in — **109,720,432 rows** — and `Query` collects every row before its caller
sees the first. That query is fixed (46,820 rows, one per declaration) and every smoke query
now runs against a real server in the suite, which nothing did before.

### A reference assembly is not walked, and a second implementation of one assembly is named

`dotnet/runtime` could not be indexed at all. Every library ships a `ref/` project beside its
`src/` one, restating the whole public API under the same assembly identity, so both minted
one `src.Symbol` per member while `codemarkup.SymbolInfo` — keyed `{symbol}`, with the
documentation on the value side — wanted one key with two values. Ingest refused it
(`ops-I4`) and the write stream died part-way through. A compilation carrying
`ReferenceAssemblyAttribute` is now left unwalked and counted; the project stays in the build
graph.

`src/coreclr/System.Private.CoreLib` beside `src/mono/System.Private.CoreLib` is the same
collision without the same answer — two real programs, one identity — so the second is left
out **by name** and `--strict` fails the run over it. Which is kept is the solution's order:
arbitrary between the two and stable across runs, because nothing in a build graph says which
implementation a reader meant.

### `csharp.FullName` carries an arity, so `Result` and `Result<T>` are two entities · **rebuild your clients, recreate your databases**

C# holds a type name at two arities in one declaration space, and `class Result` beside
`class Result<T>` is the everyday idiom. `csharp.FullName` was `{name, containingNamespace}` — a
name with the arity stripped, because that is what Roslyn's `ISymbol.Name` answers — and the four
named types key on it. So the pair was **one** `csharp.Class` with **two**
`csharp.DefinitionLocation` rows: the shape a partial class has, never an error, and
`csharp.TypeTypeParameter` hung `T` off the merged entity. A commit had already made the two mint
distinct SCIP symbols, so this was newly *visible* rather than newly *made*: before that the run
died on a `codemarkup.SymbolInfo` conflict before anything could merge.

It is `{name, containingNamespace, arity}` now, `arity` last. Over the `arity` fixture, indexed
through a real server, `csharp.Class` answers two rows named `Result` — one at arity 0 and one at
arity 1 — with a definition location each, where it answered one row with two.

**Field order is the design, not a formality.** `name` still leads, so "the fully-qualified names
spelled `Foo`" is a range; `{name, containingNamespace}` is a range over the arities; and
`{name, containingNamespace, arity}` is an **exact seek** — the query that could not be asked
before. `:plan` shows all three.

**And it completes the type-parameter decision rather than reversing it.** The named types carry
their parameters as `TypeTypeParameter` edges because a list cannot lead anything after it in a
key. An arity is that list's scalar summary, and a scalar can sit in a key where a list cannot:
the edges keep the parameters, the key gains the count.

`csharp.Name` is untouched and still holds the arity-stripped simple name, so `NameLowerCase` and
the two search predicates mean what they meant. `csharp.Method` is untouched too: it keys on
`Name` plus a `docId` that already encodes arity, which is why generic *method* overloads never
merged.

**Adding a field changes a predicate's type, not the predicate set, so no predicate id
renumbers** — the expensive half of the last flag day, and this one does not have it. `describe`
over a database created before and after shows every id paired with the same name; what moved is
the per-predicate fingerprint of the 27 `csharp.*` predicates whose type reaches `FullName`
through the `AType`/`NamedType`/`Definition` unions. `csharp.Name`, `NameLowerCase`, `Namespace`
and `TypeParameter` did not move.

**Three whole-schema fingerprints move, and eight do not:**

| schema | was | is | predicates, imports resolved |
|---|---|---|---|
| `csharp.sigla` | `0xcd1ded4ad8d8b187` | `0x13b475c0b02c4228` | 40 → 40 |
| `dotnet.sigla` | `0x32c681adade8a5f7` | `0x4e90774b9a0814cc` | 65 → 65 |
| `index.sigla` | `0x49cbd96832c1ae21` | `0x48932239a227a7f8` | 136 → 136 |

Every client carrying an old constant is refused at the handshake until it is rebuilt, which is
the designed failure. Two constants were re-pasted — the indexer's (`dotnet.sigla`) and the SCIP
converter's (`index.sigla`); the demo's is over `demo.sigla` and unmoved. The .NET package goes to
**0.4.0** in this same change, because a moved fingerprint *is* a client release — and the bump is
visible in the book's expanded rows, where a symbol reads
`nuget Boxops.Fjord.Client 0.4.0.0 …` rather than `0.3.0.0`.

`clients/dotnet/golden/` came back byte-identical, established by running `emit-golden.sh` and
hashing rather than by reasoning: all three goldens are over `demo.sigla` and two throwaway
schemas, none of which imports `csharp`.

**Measured over the reference corpus.** `Surface.slnx` indexed before and after: 40 more distinct
facts, from 12 `csharp.FullName` rows that were holding 31 different named types between them and
now hold one row each — `System.Action` at three arities, `System.Func` at three, `ValueTuple` at
seven, and `Task`/`ValueTask`/`EventHandler`/`Expression`/five `CompilerServices` builders at two
apiece. `csharp.Class` goes 1,421 → 1,426 and `csharp.Struct` 241 → 253. `quarantine/Arity`,
indexed alone, goes from 10 declarations on **5** entities to 10 on **10**, the nested pair
`ArityOuter<T>.ArityInner<U>` / `ArityOuter.ArityInner<U, V>` included.

**What the key still has no field for is the assembly**, and the corpus measures that too:
`Assemblies.Left` and `Assemblies.Right` declare one namespace-qualified name each, agreeing at
every arity, so **8** entities there are still reached by two declarations — two classes, three
methods, one field and two properties. It is unmoved by this change and is now the open item in
`docs/unified-plan/15-retire-code-sigla.md` §S3.

The gates are `ArityPairTests.Each_arity_is_its_own_class_fact_with_its_own_location` and
`EntityKeyCensusTests.Two_arities_are_two_entity_keys_and_a_partial_classs_halves_are_one`, and
the second is the one that matters: it asserts the arity pair is two keys **and** that a partial
class's two halves are one, because a fix that keyed on something per-declaration would satisfy
the first and break the second. `PartialMemberTests` holds the same contrast in a database.

The book's transcripts are re-taken from a real run rather than edited, which also picked up drift
nobody had: the run now sees 57 projects under `clients/dotnet` rather than 20, because the
reference corpus's fixture projects live there.

### `msbuild.AssemblyReference` and `msbuild.AssemblyDependent` are deleted · **rebuild your clients, recreate your databases**

Both were declared, given ids, listed in the .NET client's batch set — and **never written by
anything**. A new completeness census made that visible: `PredicateCensusTests` classifies every
predicate the client declares and asserts it behaves as classified, and this pair sat there as
`Owed` with the reason it could not be filled. The reason is why deleting beat filling: the
reference list a design-time build hands back is every resolved DLL, some hundreds of framework
assemblies per project, and nothing in it tells a `<Reference>` somebody wrote from the
framework's own. Keying an assembly on a file name would have invented an identity two producers
would spell differently, so the schema was declaring a question no consumer could get an answer
to.

`msbuild.Assembly` **stays** and its charter narrows. It is written from each project's own
output name and still joined by `Compilation` and `ProjectCompilation`, so the deletion orphans
nothing — but an `Assembly` fact can now only be one a project *in the graph produces*, never
one referenced from outside, and the schema's comment says so.

**Removing a predicate is Breaking under subset containment, so three fingerprints move:**

| schema | was | is | predicates, imports resolved |
|---|---|---|---|
| `msbuild.sigla` | `0xd97f69e6c42cf593` | `0xfad0dcb5ca7f6cd9` | 25 → 23 |
| `dotnet.sigla` | `0xc20dfe719b04e025` | `0x32c681adade8a5f7` | 67 → 65 |
| `index.sigla` | `0xea69e11d083ae95f` | `0x49cbd96832c1ae21` | 138 → 136 |

**Every client carrying an old constant is refused at the handshake until it is rebuilt** — the
designed failure, and the refusal names both numbers. The .NET package goes to **0.3.0** in this
same change, because a moved fingerprint *is* a client release. Three constants were re-pasted:
the indexer's (`dotnet.sigla`), the SCIP converter's (`index.sigla`) and — unmoved —
the demo's. The converter's had been sitting inline as a positional argument, named nowhere, so
`the_dotnet_clients_carry_the_fingerprint_the_schema_has` never saw it and its own handshake was
what noticed; it is a named `SchemaFingerprint` constant now and that gate checks all three.

**The predicate numbering moves, and that is what a recreated database contains.** Ids are
assigned by sorted fully-qualified name at create and are append-only for the life of a
database, so deleting two shifts every predicate that sorts after them down by two: in
`dotnet.sigla`, `msbuild.*` ends at 55 rather than 57 and the whole `src.*` block moves — `src.File`
is **56**, not 58, which is visible in a row printed as `#56:2` where it used to read `#58:3`. A
`FactId` packs its predicate's id in its high bits, so a consumer decoding a returned reference
against a hardcoded table would read the wrong predicate. Nothing has to detect that: every
existing database is refused at the handshake for the moved fingerprint, so a stale table cannot
meet new bytes. The .NET client's own hand-written ids move the same way — 43 constants after
the deleted pair — and `PredicateCensusTests` asserts that array is exactly its declaration's
ids.

The `census` run's audit table loses two rows. Three `Owed` entries remain, all about
solutions, and they are a separate open question. The book's transcripts are re-taken from a
real run rather than edited: ten empty predicates out of sixty-five now, where there were
twelve out of sixty-seven.

`clients/dotnet/golden/` did **not** need regenerating, which is the right answer rather than a
skipped step: all three goldens are over `demo.sigla` and two throwaway schemas of their own,
none of which imports `msbuild`. `byte_identical_with_the_dotnet_client` compares fingerprints
before bytes, and it is green untouched.

### An equality on a `string` or `bytes` key field answered rows of other values

`X = "a"` answered three rows over a store holding `"a"`, `"a\0"` and `"a\0z"` — and a join
narrowed by such a field matched the same way, since a splice is the same seek with someone
else's bytes in it. `int`, `Fact` and record key fields were never affected, and neither was the
prefix pattern `X = "a"..`, which wants those rows.

This is the sibling of the excluding-bound defect below, and the same arithmetic: a terminated
field encodes as `MARK ++ escaped(payload) ++ 0x00`, so `enc(v)` is a proper byte prefix of
`enc(w)` exactly when `w` is `v` with a NUL and more after it. A seek opened
`[prefix, strinc(prefix))` — the range of everything sharing its bytes — which is right for a
byte-prefix pattern and one value too wide for a complete field encoding. Silent, because a
constant bind **folds**: the equality is not in the residual list, so nothing behind the seek
re-checked what it let through. The same off-by-one closed the open end of a one-sided bound
behind a splice (`file = F, line >= 1000` over a `bytes` file field).

The fix is that the plan now **says which of the two it holds**. A byte-prefix pattern is
`SeekKey::PrefixRange`, a variant of its own beside the parts because nothing may follow a
partial field encoding — the rule a bounded seek's edges already followed — and a
`SeekKey::Prefix` or `Composite` is a run of complete field encodings. The first ends at
`strinc`, the second at `above_field`. Read off the byte string the two are indistinguishable,
and whichever end is picked is wrong for the other.

**A resume token for a query holding a prefix pattern is refused after this and must be
re-issued.** `PrefixRange` takes its own fingerprint tag, which is the point of the variant: two
plans holding the same bytes as the two readings open different ranges and must not accept each
other's cursors. Eight of the corpus's plan fingerprints move, all of them prefix patterns; no
other plan shape changes. The cursor **layout** is unmoved, so `CURSOR_VERSION` stays at 3, and a
folded equality's fingerprint is unmoved too — a token saved against one by an older build is
refused by the range check instead, `BadResumeKey` rather than an answer from the wrong place.

Nothing on disk moved: no marker, no encoding, no format stamp. The end of a range is query-time
arithmetic.

### The protocol is 4, which is what `bytes` always said it was · **rebuild your clients**

The `bytes` family was described as a protocol bump in three places — the doc comment on the
wire descriptor's own `TAG_BYTES`, the release note below, and the decision that accepted it —
and `fjord_wire::protocol::VERSION` stayed at 3. It is 4 now, and the .NET client's
`ProtocolVersion` with it. **A client built before this is refused at the handshake until it is
rebuilt**, which is the designed failure and the reason the field exists.

The schema fingerprint does not cover this, which is the part worth understanding. A peer may
open a connection *without* asserting a schema and then ask the server to describe its own —
that is how a client discovers what a database holds. Such a peer, built before `bytes`, agreed
about the protocol at the handshake and then met descriptor tag 5 with no case for it, failing
mid-stream on `UnknownRefForm`. Version 2 was minted for a change of exactly this shape, for
exactly this reason: an older peer should be told it speaks a different protocol rather than left
to fail a comparison it cannot interpret.

### An excluding bound on a `string` or `bytes` field answered the wrong rows

`X > v` dropped rows that satisfy it and `X <= v` returned rows that do not, whenever the
comparison folded into a seek on a `string` or `bytes` key field and the stored values differ by
a trailing NUL. `>= v` and `< v` were always right, and `int` was never affected.

The cause is the storage codec's escape scheme meeting a byte-prefix successor. A terminated
field encodes as `MARK ++ escaped(payload) ++ 0x00`, and `escaped` writes a payload NUL as
`0x00 0xFF` — so `enc(v)` is a proper **byte** prefix of `enc(w)` exactly when `w = v ++ 0x00 ++ …`,
and every such `w` is strictly greater than `v`. The excluding edge was `strinc(prefix ++ enc(v))`,
the successor of everything sharing that prefix, which cuts those greater values off with the
value's own rows.

It was silent, and that is the part worth stating: folding a comparison into the seek **removes it
from the residual list** — the range is meant to be the exact answer rather than a superset — so
nothing behind the seek re-checked the boundary.

The edge is now `above_field(k) = k ++ 0xFF`, which lands between one value's keys and the next
value's rather than at the end of a byte prefix. Every field mark is at or below `MARK_BYTES`
(`0x53`) and a group terminator is `0x00`, so a key that continues *at* `v` continues with a byte
below `0xFF`, while a NUL-extension of `v` continues with `0xFF` itself. It is also total where
`strinc` is not — an all-`0xFF` prefix has no successor.

**Live since 0.1.0 for `string`**, where it needed a NUL inside a stored string to show. The
`bytes` family made it ordinary rather than exotic, which is how it was found.

### The exhaustiveness probe no longer eats the edit it refuses to touch

`scripts/check-exhaustive.sh` armed `trap restore EXIT` — a `git checkout` of the file it is
about to edit — *above* its dirty-tree guard. So the guard's own `exit 2` fired the trap: the
script printed "commit or stash them first" and then discarded exactly the unstaged changes it
had just declined to touch, with no stash and no reflog entry behind it.

The window is the one the script is for. `AGENTS.md` says to run it "when adding one, or when
changing a match that dispatches on a type" — which is to say while `schema.rs` or `syntax.rs`
is open and half-written.

The trap is armed below the guard now, and `scripts/test_check_exhaustive.py` holds the order
against a throwaway repository rather than this one, because a control for *does it destroy
uncommitted work* must not be able to destroy any. Three exits are provoked: a dirty target is
refused with its edit byte-for-byte intact, an unknown argument touches neither file, and the
throwaway `Probe` variant is still gone after a run that ends in failure — so the restore is
not conditional on success. It joins the required `test` job; the probe it guards stays out of
CI, because that one fails the build by design.

### A SCIP index is an ingestion path — `scip2fjord`

Every language with a SCIP indexer reaches a Fjord database through one program:
TypeScript, Java, Scala, Rust, Python, Go, Ruby. It reads the index, converts the positions,
projects the kinds, and writes the same `codemarkup` surface a C# index has — so a UI reads
one shape whatever produced the facts.

It references the client library and **no indexer**, which is what proves the write seam was
really published rather than merely renamed. No protobuf package either: four messages and
eleven fields, in a format that is varints and length-delimited bytes.

**Positions are the work.** SCIP counts characters — UTF-8, UTF-16 or UTF-32 code units
depending on what the indexer was written in — and this schema counts UTF-8 bytes from the
start of the file. The fixture index has an `é` in it for that reason: an implementation
right about ASCII and wrong about everything else passes every other assertion.

What it does not write is a declaration layer or a type graph. A SCIP index contains
neither, and inventing them per occurrence would put facts in a database nothing could stand
behind.

### The write path is `Boxops.Fjord.Client`'s, not the indexer's

`IBlockTarget`, `BlockWritten`, `FjordTarget` and `FactSink` are public in the client
library. None of them says anything about Roslyn: the batching, the bounded queue, the
writer threads and the latched-failure rule are generic write support, and the only reason
they lived in the indexer is that the indexer is where they were written.

`FactSink` takes a **schema**, not a producer. It needs to know how many predicates exist
and how to encode one, and nothing else.

A refusal now names the predicate whose block was in the writer's hands. A database rejects
a *fact* and can say which predicate; it has never heard of the declaration behind it — so
without this the answer to a multi-hour run that ended in a refusal was "one of eighteen
million facts".

### One database per target framework

A project compiled for `net8.0` and one compiled for `net10.0` are different programs, and
no key in the schema can hold both. The indexer used to keep the newest and throw the rest
away; it now writes `code#net8.0` and `code#net10.0`, and each says which framework it holds.

**Compiled as, not compatible with.** There is no nearest-compatible reduction: a project
with no `net8.0` result is absent from the `net8.0` index rather than present under a target
MSBuild never built it for. `--framework` selects one, the run names every project it leaves
out, and `--strict` makes that a failure.

`config.Setting` has a producer at last — nine dimensions, `framework` exactly once. Every
axis a database was resolved against used to be implicit, and one of them cost real time:
an index whose paths are relative to a root nobody wrote down can only be matched to a
checkout by inference.

### A checkout that had been built indexed as nothing at all

`CoreCompile` is incremental, so after any ordinary `dotnet build` MSBuild skipped it — and
the compiler command line it would have logged is the entire content of a design-time build.
Every project came back succeeded-with-no-result, which the loader reported as a failed
build, naming a target the project was never going to have. **A run over a repository
anybody had built wrote nothing.**

Four more defects in the same area, each invisible from inside the code:

- **Adding a project pulled in projects nobody asked for**, building them during what is
  supposed to be pure bookkeeping — and left the compilation holding each referenced project
  twice, once as a project and once as its assembly, so every type in it was ambiguous and
  Roslyn answered `null` rather than choosing.
- **A solution naming a project through `..`** produced no results for it: the path is
  carried unnormalised while MSBuild reports the normalised one.
- **A project the glob missed and the build found** contributed nothing, and the reference
  edge pointing at it was dropped for want of a target.
- **A file outside the index root** was named `../../../.nuget/packages/…`, which depends on
  where the root happens to be.

A transient MSBuild failure is now retried and a deterministic one is not — the distinction
being that a throw says nothing about the project while a clean answer with no compiler
invocation has told the truth about it. Retrying both is how a broken repository takes three
times as long to say so; retrying neither is how the project set depends on `--jobs`.

### The walk has no gate, and the index does not depend on how many threads walked it

One lock stood around everything downstream of a symbol — the memos, the counters, the sink
— so eight walker threads took turns to write. It is striped per predicate now, and the
memos follow the rule that makes concurrency safe here: built outside, published with
`TryAdd`, emitted by the winner, and **a cycle broken on the thread's own stack** rather than
on a shared marker, which would have had two threads writing facts of different depths under
one key.

Over this repository: 103,106 facts at one job and 103,106 at eight, 8,161 facts/s against
12,282, and 523 of those facts waited for a batch for under a twentieth of a second.

The writer default was measured rather than assumed and stays at 1: more writers remove the
stall and the walk gets slower anyway, which is the crossover being a property of corpus size
rather than core count.

### The measurement register is closed until a 1.0 pass

`bench/FINDINGS.md` carries one banner saying every number in it is superseded, and the
twenty sections below are left exactly as they were taken. Four things happened underneath
it and any one would have been enough: the schema every figure was measured over is
deleted, the mode that built the corpus is deleted, the Glean comparison the write-path
entries turn on is retired, and cost-based reordering and recursion are still ahead of the
read path.

**Closed rather than amended, and that is the decision.** A measurement is only worth
reading against the tree that produced it, so rewriting these to look current would destroy
the one thing they are still good for. What survives is stated instead: five lessons, each
banked in the tree with a guard — key field order decides a join's cost (§2), interning is
most of what ingest spends (§12, §13), the plateau was the connect and the allocator (§18),
two defects found and fixed (§10, §20), and a new scalar family is a compile error rather
than a corrupt row (§19). The instruments survive too, and *"what is still open"* is kept
whole as the next pass's inbox: an unmeasured question is worth more than a stale answer.

Four run gates recorded into the register and are re-cut with it. One of them, R0's, had
been unrunnable for longer than that: it asserted `Conflicts == 0` against a counter the
semantic key removed, and `M == 0` against a counter that never existed in the tree or the
plan.

### `--syntax-only` is deleted, and a run that cannot resolve refuses

The mode skipped semantic resolution to index faster. The governing rule is that *a run
that cannot resolve assemblies or types fails, loudly, rather than emitting a degraded
fact*, and a mode whose whole purpose is to skip resolution is the exception that rule
cannot survive. `--skip-files` goes with it, having existed only to make syntax-only runs
finish.

An indexer that builds no project now throws and says which of the two happened — nothing
found under `--source`, or every project failed — rather than writing a small index that
looks like a working one.

### The Glean comparison is retired; Fjord stands on its own

The capability ledger, the read-path comparison plan, the Angle translation of the
benchmark schema, the script that ran both systems, `GleanFacts.cs` and `--glean-out` are
all deleted. Every number the comparison produced was already void — measured over
predicates a later change deleted — and maintaining a translation of somebody else's schema
to keep a void comparison runnable is a cost with nothing on the other side.

**Provenance stays, because deleting a citation loses the reasoning rather than the
comparison.** `csharp.sigla` still says it is a translation, and `codemarkup`'s
vocabularies still name their sources — their discriminants are frozen *because* they are
citations, and a reader who thought we invented the numbering would feel free to renumber
it.

### `schemas/code.sigla` is deleted; the .NET indexer writes `schemas/dotnet.sigla`

The worked-example schema and the real producer's schema were one file, and it could not be
both. It is now two.

**`dotnet.sigla` (`0xc20dfe719b04e025`) is what the indexer writes** — 67 predicates,
declaring none of its own, importing `src`, `config`, `msbuild`, `csharp` and `codemarkup`.
One declaration predicate keyed `{module, name, line}` becomes a per-kind entity layer with
a symbol identity that does not move when a file is reformatted: **`src.Symbol` is a
spec-conformant SCIP symbol** under this producer's own scheme token, `scip-csharp-2`, with
the database naming the scheme it holds in `config.Setting {dimension = "symbol-scheme"}`.
A symbol with no global name — a local, a label, a member inside a method body — gets no
string rather than a synthesised one that would have to be invalidated;
`codemarkup.FileLocalXRef` answers those span to span.

**`demo.sigla` (`0x03678fcd1e7924e3`) takes the fixture role and grows to earn it** — eleven
predicates covering every construct the type model can hold: the three scalars, records flat
and nested, a value side that is a scalar and one that is a record, references, unions with
payloads of every kind including empty, a single-alternative union, a keyword as a field
name, and a named type. It is what the interactive site lowers, what the benchmarks measure
over, and what the byte-identical test states independently in Rust.

**A client may declare only what it writes**, and that turned the switch from a 67-predicate
big bang with no gate until the end into ten predicates against a database of sixty-seven,
then a layer at a time. Predicate ids are the client's own, a block header carries the
predicate's *name*, and a nested reference takes its predicate from the field's declared
target, so nothing positional crosses the wire. Declaring less asserts nothing less: the
fingerprint is carried rather than computed, so a stale one is still refused — and since it
therefore says nothing about the shapes, what checks a transcription is a fact of every
declared predicate written and read back.

Two things went with the file. `flag-day.sh` is retired: every step it walked is a test now,
which is where a checklist belongs. And the Roslyn side gained an `Inexpressible` counter —
a signature this layer cannot key is dropped and *counted*, never hidden — which promptly
caught a test workspace built without metadata references that was indexing one type out of
nine.

### `src.FileLineStyles` holds opaque bytes, and fjord ships no codec

Syntax highlighting is a payload fjord stores and does not interpret. There is no fjord
format for it, no vocabulary of token types, and no codec in any crate: the schema says
`bytes`, `config.Setting {dimension = "style-encoding"}` names the format and its legend
together, an unrecognised value renders those lines plain, and absent means "not
tokenised".

The alternative was fjord defining a token vocabulary, which would have made every
producer's classifier translate into ours and every consumer's renderer translate back out
— two lossy conversions to reach a format neither end wanted. The .NET indexer carries LSP
semantic tokens as **the producer's choice**, marked as such.

### The .NET side has a test project, in the job that is already required

`Boxops.Fjord.Tests` runs on every pull request, added to the existing `test` job rather
than to a new one. A new `dotnet-test` job would not be a required check until a repository
ruleset was edited — an admin action, audit-logged, easy to forget, and invisible when
forgotten — so the gate for six runs' worth of work lives behind a check that is already
enforced.

### Five reference schemas, and `index.sigla` — the set composes

`csharp` (31 predicates), `msbuild` (14), `typescript` (35), `npm` (14) and `bundle` (22), plus
a composite that declares none of its own and imports the other eight. **136 predicates in 9
files**, and `schemas/` goes from two files to eleven.

These 118 predicates are **not populated by anything in this repository**. They ship as
declared, checked, fingerprint-recorded schemas because a schema file costs a binary nothing —
nothing in `schemas/` is embedded except by an explicit `include_str!`, and a release carries
no schema files at all. What fjord promises is the shapes and the vocabularies' numbering, not
tracking LSP, SCIP, Yarn or webpack releases on a schedule; a vocabulary that has to grow does
so through its `other : string = 0` valve.

**The two queries in the composite's header are integration tests rather than illustrations.**
Every reference in one file resolved to where its target is defined *for any language*, and a
symbol joined to the project that compiled the file it sits in — across three namespaces filled
by three different producers. Neither is expressible across three separate databases, because a
`FactId` does not leave the database that issued it (I11). The fixture is a TypeScript file
referencing a C# symbol defined in a C# file compiled by an MSBuild project, and nothing in
either query says which language anything is.

`csharp.EntityXRef` joined to `csharp.DefinitionLocation` through a shared union-typed variable
is the end-to-end payoff of the `unify` fix: a seven-alternative union in two key positions,
which was `reject/type-mismatch` and no plan at all until that arm existed.

`every_vocabulary_is_contiguous_and_unique` walks every union in all 136 predicates and asserts
the discriminants are unique and contiguous from their lowest. These sit in keys, so I10 froze
them on landing and a transcription slip in a twenty-one-line table is permanent — which no
reviewer reliably catches and no other test would.

### `schemas/codemarkup.sigla` — one surface a UI can read

Ten predicates over `src`, and the whole layer rests on one decision: **the join key is a
string**, `src.Symbol`, and not a union over languages.

Key a definition on `{ csharp : … | typescript : … }` and a C#-only index and a
C#-plus-TypeScript index carry *different* `Definition` predicates, because appending a union
alternative is Breaking — I10 freezes discriminants and `schema diff` reports even an append
that way. One UI could then not read both, which is the entire purpose of a
language-independent layer. Both halves of that are tests rather than paragraphs: appending one
alternative to a union used in two keys breaks exactly those two, and every `codemarkup`
predicate has the same fingerprint resolved alone or inside a composite holding two other
language layers.

The second reason is cross-database. A `FactId` is a predicate tag plus a per-predicate
sequence (I11), so it means nothing in another database — and "who references this, anywhere"
is a fan-out across several. A string survives the trip; an id does not.

`Kind`, `Role` and `RelationKind` are **citations rather than inventions** — LSP's `SymbolKind`
1–26 verbatim, SCIP's `SymbolRole` projected, Glean's relation kinds — because they sit in keys
and their discriminants froze the day this shipped. `other : string = 0` is the only valve.
One loss is stated rather than hidden: SCIP's `SymbolRole` is a *bitmask*, a reference can be a
definition and an import at once, and this stores the mutually-exclusive projection a UI
filters by.

Nothing existing moves — a new namespace in a file of its own.

### `schemas/src.sigla` — one shared source layer · **breaking, and a client rebuild**

`schemas/code.sigla`'s fingerprint moves from `0xb08eea634e866a75` to `0xe044df7620885507`.
(That file is **deleted** later in this same release, above; the flag day below is what it cost
while it existed, and the layer it moved to is what survives.)
**Every client carrying the old constant is refused at the handshake until it is rebuilt** —
that is the designed failure, and the refusal names both numbers so an operator can tell a
stale client from one pointed at the wrong database. The .NET package goes to 0.2.0 in the
same change.

`code.sigla` now **imports** `src` rather than declaring its own file layer. Three schemas
used to declare their own `File`, each "owned here so the schema resolves standalone", and the
cost of that came due: `content.File "x"` and `csharp.File "x"` are different types naming the
same file, so the join that renders a search hit — a definition in one index, the bytes in
another — could not be written in sigla at all. It was written in JavaScript, and it held only
because two producers agreed on a string by convention.

**The change is exactly eight predicates added and one removed, with every survivor
byte-identical**, and that is asserted rather than described:
`the_source_layer_breaks_exactly_one_predicate` fails on a second broken name or on any
survivor whose fingerprint moved. Eight and not nine because `src.File` *moves* into
`src.sigla` rather than arriving — a `Predicate` carries no file for the canonical form to
read.

**`src.Line` is deleted** in favour of `src.FileLine`, whose value is the line's text plus
three offsets rather than a bare string. `start` is a UTF-8 byte offset and `cstart` a UTF-16
code-unit offset — not the same number, because a codepoint above the BMP is four bytes and
two code units — and which one a span means is declared once per database by
`config.Setting {dimension = "position-encoding"}`. The line table is therefore the conversion
table.

Two errors inherited from the proposal are corrected here rather than shipped. An integer
range is a **comparison statement** (`S >= X`) and not `start = X..`; `..` is the string-prefix
operator. And an offset *at* the last line's start is an exact hit — only an offset **past** it
returns nothing, which is when a consumer falls back to `FileInfo.lines`. That fallback is the
common case for a reference in the last line of a file, so a consumer reading empty as "not
found" fails on every one of them.

`bench/FINDINGS.md` §1's `src.Line` row was marked for a re-run: the seek figures are about the
key, which is unchanged, but the byte totals are not. The register has since been closed whole,
above, so the re-run is the 1.0 pass rather than a scheduled repair.

### `fjord-viewer` is retired

The code-search site is gone, and a release now carries **two binaries rather than four**: `fjord`
and `fjord-x86_64-linux-musl`. What replaces it is a browser application — React and Vite, with a
WebAssembly client — and the reason is the rendering rather than the taste.

A source view is a **merge of two independent sets of ranges over one line**: syntax runs and
cross-reference anchors, split at the union of both boundaries and emitted as one correct nesting.
Server-rendered HTML does that once, and then a virtualised scroll over a 50,000-line file cannot
reuse any of it, and neither can a hover, a filter or a selection.

It proved what it was built to prove — a viewer is an ordinary consumer of the protocol, needing no
privileged access to a database — and building it is what found the two predicates the schema was
missing, a file's cross-references keyed by file and a case-folded search index, because the
questions a UI asks turned out not to be the questions the schema answered. Nothing in the
workspace depended on it.

**If you were running it**, there is no drop-in replacement yet. The last release that carries it
stays on the releases page and keeps working against any database it worked against before; a
database's schema is embedded and frozen at create, so nothing about an existing index changes
underneath it.

One thing this repository now owes the replacement, recorded so it is not discovered late: a
browser can open neither a Unix socket nor raw TCP, and those are the whole of the client's
transport today. The answer is a **WebSocket listener carrying the same frames** — one protocol,
one codec, one set of goldens — rather than a second, JSON-shaped surface. It will be
default-closed, as TCP is.

### `schemas/config.sigla` — a database says what it was built for

One predicate, `config.Setting {dimension, value}`, for the question a tool holding forty
handles has to ask: *which one is this*. An instance name it can only string-match on is not an
answer, and the sharp case is a build axis that appears nowhere else in the index — under
nearest-compatible target resolution a `netstandard2.0` project inside a `net9.0` index records
`netstandard2.0` in its own compilation facts, correctly, so the resolution root is
unrecoverable from the facts.

Dimension-leading so a lookup is a seek; **key-only** so a dimension may hold several values,
which `dimension -> value` could not say because the second write would be a conflict rather
than a second fact. Both fields are strings and neither is a union: a union would freeze the
vocabulary on the day it shipped (I10) and make every new axis a Breaking edit to a predicate
every published index carries. The reserved list lives in the schema comment instead.

**`position-encoding` is the one worth reading.** `utf8` or `utf16`, declared once per database
and the unit of every offset and column in it — SCIP's answer rather than a unit per span, and a
mixed-encoding database is deliberately not expressible. A database that does not state it is
read as `utf16`, because that is what Roslyn and the TypeScript compiler actually count. The
unit that agrees with neither is a renderer walking `chars()`: one per codepoint where the
producer counted two for anything above the BMP, in range and pointing at the wrong text, which
reads as a styling bug rather than an off-by-one.

Nothing existing moves — a new namespace in a file of its own.

### `finish` writes the data to tables, which it did not

`Catalog::seal` called `persist` then `compact`. `persist` fsyncs the write-ahead journal;
`compact` merges already-flushed segments. **Neither touches a memtable** — so whatever ingest
left resident when a database was sealed was written to no table at all. It stayed in the
journal, invisible to the merge that followed, and every read of it came from a memtable
recovered at open rather than from the merged tables sealing exists to leave behind. `compact`'s
own doc prices a re-seek into an unmerged tree at up to 180×.

Measured on the same corpus both ways — 520,000 facts:

| | without the flush | with it |
|---|---|---|
| tables after `finish` | **1,176 kB** | **17,120 kB** |
| journal after `finish` | 73,376 kB | 73,376 kB |
| the instance on disk | 74,572 kB | 90,516 kB |
| `finish` | 4.97 s | 9.26 s |

Read the first row: half a million facts came to 1.2 MB of tables.

**Two consequences worth knowing before upgrading.** `finish` costs 1.86× more, which is the
flush doing real work — it is the operation whose whole job is to say *this is finished*. And a
sealed directory is now **21% larger**, because fjall reclaims a sealed journal only inside its
own flush worker, above a threshold of its own, with no public API to ask; so the tables are
written *in addition to* the journal rather than instead of it. The trade is a table-backed read
path, paid for on every query forever, against a one-time larger artifact.

`FJORD_META.bytes` is documented rather than changed: it is the on-disk size of the instance
directory at the moment of sealing, journals included. Not a logical fact count.

No identity moves — `ops-I4` hashes the facts, and the test corpus seals to
`0xbd38b7d3971a1c5d` on both paths, which is what makes a flush a flush.

The `ops-I*` table in the invariants registry gains its first Guard column entries.

### `import ob` answered by a file declaring `schema base` says so

A file is located from the import name alone — resolution never inspects the `schema <name>`
head it finds there — so a mismatch used to resolve both files and then fail
`reject/unknown-name` at every reference into the namespace, reporting the symptom everywhere
and the cause nowhere. It is now `reject/namespace-mismatch`, reported **at the import**, and
it names both: *"`ob.sigla` declares no namespace `ob` — it declares `base`"*.

The schema corpus can state a **cross-file** case, which it could not before: doing so needed a
filesystem, and a corpus that writes temp directories is a corpus nobody runs. `resolve_from`
made them cheap, and seven arrived at once — an import that brings in what it names, a named
type moved into an imported file, identical *and* differing redeclaration across two files, a
namespace mismatch, a cycle, and a diamond.

**Two corrections to what the book said.** Identical redeclaration across two files rejects —
the book said it did not — and that is the right behaviour rather than a wart, because a
namespace split across files has exactly one declaration site per predicate. And the
wire-protocol page now says where a predicate id comes from: sorted fully-qualified name,
`fjord.*` last, assigned at create and append-only for life. A predicate whose name sorts early
therefore *inserts* an id rather than appending one. That never leaves the database — a block
header carries the name — with one exception, now written down: a `FactId` packs its predicate's
id in its high bits, so a consumer decoding a returned reference's tag against a hardcoded table
reads the wrong predicate the day the numbering moves.

`predicate_ids_are_assigned_by_sorted_qualified_name` gates that rule across a schema that
**spans files**, which is what is new here; `ids_are_assigned_by_sorted_qualified_name` has
gated it within one block since before this release. The reserved half — that `fjord.*`
numbers last — is gated by the same test's `fjord.db` block, and dropping the reserved key
from `lower`'s sort makes it fail. Every schema file added from here on relies on both.

### A schema that spans files, resolved without a filesystem

`fjord_db::read_schema` now takes the **set** of sources, the entry first, and follows the
imports through it — so a producer embeds its schema with `include_str!` and a browser build
can open one with an `import` in it. It touches no filesystem, and that is mechanical rather
than a promise: the filesystem provider sits behind a default-on `fs` feature, so
`cargo check -p fjord-schema --no-default-features` is a compile error the day the embedded
path reaches for it. CI runs it against `wasm32-unknown-unknown`.

**This is a breaking change to `read_schema`'s signature.** It was `(name, source)` and lowered
one block of source; a schema with an `import` came back silently missing everything it
imported, which is a database full of rows nobody can read back. The old shape had no way to be
right about a multi-file schema.

One algorithm, two providers, and a differential says so: every multi-file case in the corpus
is resolved twice — once from a real directory, once from the same text in memory — and the two
must agree on every predicate, every per-predicate fingerprint, the schema fingerprint, and the
rendered diagnostics. Two clauses are licensed to differ because they are each provider's own:
how it names a source, and its account of where it looked.

`Resolved::files` is `Vec<String>` where it was `Vec<PathBuf>`, since an embedded set has no
paths. `fjord schema check` prints the same thing.

`schemas/` gains a recorded-fingerprint test — a shipped schema's number is what a client
carries as a constant, so an accidental edit to one should be a red suite rather than a refused
handshake at somebody's site.

### A `bytes` scalar family, and the `0x…` literal

A schema can declare a field holding **uninterpreted bytes**: `predicate FileDigest : { file :
src.File, digest : bytes }`. Not validated as anything — that is the whole of the type — and
ordered by `memcmp` over the payload, which is what the storage codec's escaping already
bought and what a length prefix would have thrown away.

Written in a query as `0x…`, lowercase, two hex digits a byte. Its own literal rather than a
widening of the string rule, which would have made every existing string literal ambiguous,
and lexed permissively so `0xzz` is one token with a named diagnostic — `lit/bytes-digit`,
beside `lit/bytes-empty` and `lit/bytes-odd-digits` — rather than a caret between two tokens.
The literal lands with the family rather than later because a digest lookup is the reason
anybody wants the type, and because `print::literal` emits `0x…`: without the lexer rule that
would be the one place the printer produces text sigla cannot read back.

**`MARK_BYTES` is `0x53`, appended, so `bytes` sorts after a union rather than beside a
string.** That reads oddly and is not taste: [I3](web/src/content/invariants.mdx#i3) freezes the
marker table and I15 checks the format stamp for *equality* at open, so renumbering is a
`codec` bump and a `codec` bump makes every database written by 0.1.0 unopenable. The wart is
taken, and the ordering is unobservable — a field has one declared type, a union discriminates
by tag before any payload is compared, and a record's fields are positional, so no query can
put a `bytes` and a `string` on the two sides of one comparison.

Four tag tables each took their own next free number, none derived from another and none
shared with `string`: the wire descriptor 5, the content identity 9, and the plan fingerprint
5 for a type and 6 for a value. Sharing the identity hash's number would fold `"ab"` and
`0x6162` together, so two databases holding different data would hash alike.

**It is a protocol bump.** A peer built before this meets descriptor tag 5, has no case for
it, and refuses the stream rather than reading the field as a `string` and handing its caller
bytes that are not text. The .NET client ships the type in the same change, with a third
golden corpus of its own — and `blocks.txt` and `unions.txt` came back byte-identical from a
full regeneration, so nothing already on the wire moved.

In JSON it is a bare lowercase hex string, **untagged**. Both live renderers hold the type
when they render, so every consumer that can interpret the field has the schema too; the one
that loses is a reader of detached JSON text with no schema, for whom `"00ff"` is
indistinguishable from a string whose content happens to be hex. Stated, rather than paid for
by every consumer on every row.

Nothing existing moved **for `bytes` itself**: `schemas/code.sigla` was still
`0xb08eea634e866a75` when this landed, the format stamp is still codec 1 / storage 1, and the
corpus's positional plan-fingerprint list took pure insertions. (That fingerprint moves later
in this same release and the file is then **deleted** — see the source layer above. The number
here is what `bytes` cost, not where the release left it.)

### A union-typed variable can be shared by two generators

`X where test.Tagged {what = W, id = X}; test.Label {id = _, what = W}` plans and runs. Two
structurally identical unions never compared equal: `unify` had an arm for every other shape
and a catch-all underneath, so the second mention of a union-typed variable reached the
catch-all and the error was built from the two sides it had just failed to compare — which are
equal, hence *"expected {…}, found {…}"* with one type printed twice. The workaround was one
query per alternative.

Alternatives are compared **as a set** of *(name, discriminant, payload)*, by discriminant and
never zipped: they are held in declaration order and permuting a declaration moves no stored
byte, so two orderings are one type. The name is checked as well as the discriminant, because
the fingerprint's canonical form writes `name:type=disc` — two unions differing only in an
alternative's spelling are different types on disk, and must be different types here.

A genuine mismatch now names the alternative the two sides first differ on, in discriminant
order, and how: an alternative only one of them declares, one discriminant with two spellings,
or a payload that does not unify. It reports through `reject/type-mismatch` as before — a
message improvement is not a reason for the taxonomy to grow.

Nothing else moved. No schema fingerprint, no cursor, no stored byte, and no plan fingerprint
of any query that already planned — the corpus's positional hash list gained two entries and
changed none. `flatten` needed no work: a union-typed register splices into a key position as
any other field does, and both sides encode a union identically.

### An order comparison on the seek-terminal field is a range, not a filter

`X < 7`, and its three siblings, against a constant on the key field that **ends a seek
prefix** now fold into the seek as a bounded range instead of filtering rows the scan already
read. `{n = Ln} where F = content.File "…"; L = content.Line {file = F, line = Ln}; Ln >= 1000;
Ln < 1200` opens the scan at line 1000 rather than at line 1 — the cost of a window stops being
the cost of its offset. Measured on the fixture shape rather than argued: the folded plan reads
its ten rows where the filtered one reads a hundred to answer the same ten.

It is [I1](web/src/content/invariants.mdx#i1) being spent, and the half of it that had never
been: the encoding is order-preserving, so one contiguous run of the *value* order is one
contiguous run of the *key* order, which is what makes the range the exact answer rather than a
superset. The registry said as much and said no query lowered one; now one does.

Four rules keep it honest, each of them a wrong answer if got wrong. The bound is **terminal**
— every field before it fixed, nothing after it in the seek — and that is structural: the edges
are fields of `SeekKey::Bounded`, not entries in a parts list something could append to. It is
against a **constant** only; `A.x < B.y` and `N < "a".."` still filter or are refused by name.
The **first bound of each sense** takes the seek and a second of that sense stays a residual.
And a folded bound **leaves** the residual list, because the range is exact — but only where
every branch of a level folded it, since two alternatives are two key layouts and a field
terminal in one can sit behind a capture in the other.

A range is in the plan fingerprint, both edges and their inclusivity, so a resume cursor issued
against one window is never accepted by a plan with another — and the scan's resume position is
now checked against the range rather than against the prefix, or a bound spent by the seek
would be given back by the resume. No `CURSOR_VERSION` bump: a fingerprint that moves is the
mechanism, not a casualty.

### A fuzzy **prefix** match: `"parse"~<2`

`~` measures the edit distance to the whole stored string, which is the wrong question for a
search box: a five-character term is never within three edits of a fifteen-character
identifier, however well it prefixes it. `~<` asks whether some **prefix** of the stored string
is within the distance instead. Over 148,809 identifier-shaped names, `"parse_node"~1` answers
5 rows and the misspelt `"parsr"~<1` answers 7,416.

It is anchored, not a substring search — `"parsr"~<1` reaches `parser_function` and not
`my_parser_function` — which is what keeps it a set of ranges the automaton seeks between. `~`
is unchanged in meaning, in rows and in fingerprint; the two share one machine, one pair of
bounds (`1`–`3` edits, 63 characters) and one deferral for `!=`. Either may guide a seek or run
as a filter, and where a level carries both, `~` takes the guide because it is the one whose
states go dead on a long key.

A term no longer than its distance matches every stored string through the empty prefix. That
is left legal and documented rather than refused: it is what a search box does on the first
keystroke.

Anchoring is a **field on the plan**, folded into the residual and guide fingerprint tags, so a
resume cursor taken under one question is never accepted by the other — no `CURSOR_VERSION`
bump was needed. Two guards are new to it: an accepted row is not decoded past its accepting
prefix, and a band of keys sharing one accepting prefix is walked once rather than per row.

### `fjord` allocates from mimalloc

The tool links mimalloc as its `#[global_allocator]`, which is a whole-program choice and so
belongs in the binary rather than in a library every consumer would inherit it through. Under
concurrent scans glibc serialises the scan path's per-chunk allocations on its per-arena
mutexes; mimalloc's per-thread caches do not. The four workload medians improved 5–10% on an
8-core box with the load generator resident on it; individual round-pairs ranged from 4.7–14.5%,
and the gain was +38% at core saturation on a 14-core box —
[`bench/FINDINGS.md` §18](bench/FINDINGS.md). `the_global_allocator_is_mimalloc` is the guard
that catches the attribute going missing, since dropping it leaves a binary that still builds
and passes, only slower.

Both published binaries carry it, the statically linked one included, so the allocator is no
longer what separates them — what separates them is musl's libc, and nothing is measured on
that build.

### `Connection::discard`

A result read to its end with **no row decoded** — the server does the whole query, and the
client stops short of the one cost that is only ever the client's. It is what a load generator
should consume with, and it is not a cancel: nothing is cut short, so what it reports is the
server's own count. Decoding rows in a co-resident generator took ~40% of the box, which made
every throughput number partly a measurement of the generator.

## 0.1.0 — 2026-08-21

The first published artifact. Everything below is *what is there*, and the
[gaps](#what-is-not-in-it) are as much of the release as the features.

### Install

```bash
cargo add fjord-db                              # the Rust client
dotnet add package Boxops.Fjord.Client          # the .NET client
```

Or take the binary — `fjord`, the tool, and `fjord-viewer`, the code-search site — from the
release, which carries SLSA provenance naming the workflow that built it:

```bash
curl -LO https://github.com/boxops-uk/fjord/releases/latest/download/fjord
chmod +x fjord
gh attestation verify ./fjord --repo boxops-uk/fjord
./fjord --help
```

Each release also carries `fjord-x86_64-linux-musl` and `fjord-viewer-x86_64-linux-musl`: the
same code linked statically, with no glibc floor at all, for an older distro, Alpine or a
`scratch` container. Take those only if the one above will not run — musl's allocator is
slower under the load a server puts on it.

**Linux x86_64**, dynamically linked, needing **glibc 2.34 or newer** — Ubuntu 22.04, Debian
12, RHEL 9 and anything later. That is measured on the binary CI produces rather than inferred
from the runner it is built on. The store root's lock is POSIX `flock` and the default
transport is a Unix socket, so Windows is out of scope rather than untested; other Unix targets
are expected to work and are not built or tested by CI.

### The engine runs in a browser, and the design book runs it

The storage seam split from its backends — `fjord-store` is the `FactStore` trait and the
shared fixtures, `fjord-store-mem` and `fjord-store-fjall` are the two implementations — which
is what lets the engine compile to `wasm32-unknown-unknown` with no filesystem under it.
`fjord-inspect` is the JSON view of every construct (tokens, the parse tree, the lowered tree,
the plan, a run's steps, the stored rows), and `wasm/` is the module that carries them into a
page: 366 KB, 151 KB over the wire.

So [the design book](https://boxops-uk.github.io/fjord/) *is* the engine. A `:::demo` block in
a page is a running lexer, parser, typechecker, planner, executor or database table, editable
in place, and `/playground` is every view of one query at once with the executor steppable over
real rows. The pages are `website/content/`, parsed by both renderers rather than copied, and
the smoke check compares them page for page — a dialect that drifts is a page that reads
differently depending on which copy you found. `python3 website/serve.py` is still the copy
that reads with no toolchain.

### The documentation is one body, and it is tested

The design book is the website, verified claim by claim against the tree; its
invariants page is the canonical registry. `AGENTS.md` is the working contract for
contributors, `PLAN.md` is a roadmap rather than a phase tree (with the auth design and the
settled-decisions record inside it), and the two Glean documents merged into one (retired whole
in a later release, when the comparison was).
CI builds the site strictly and runs `scripts/check-docs.py`, which fails on a broken link, an
invariant citation the registry does not declare, a reference to a retired document, or a
build-plan phase number in code — each a way the documentation actually went stale once.

**And it is published by the same pipeline that ships the binaries.** Every push to main
deploys the interactive site to <https://boxops-uk.github.io/fjord/> — after the suite, the
drift gate, and the bundle being driven in a real browser — and every release carries that
bundle as an attested `fjord-docs-site.tar.gz`. Every page in it is a file rather than a
fallback, so a link into the middle of the book is a page and not a 404.

**Every error state is demonstrated by a test** that provokes it and asserts it at its
contract layer, fjall/OS bubbles excepted; the engine's corpus gate now covers every
diagnostic code, not only the deferrals. Comments across the workspace state the risk they
guard rather than the history of how the code got there.

### What is in it

- **An immutable fact database.** A database is created against a schema, written to, sealed,
  and thereafter only read. Facts are typed records identified by a `FactId`, grouped by
  predicate, stored in an LSM.
- **sigla**, a typed Datalog-flavoured query language: generators, joins, records, field
  access, constants and folding, aliases, constraints, denials, four comparisons, integer
  arithmetic, negation, disjunction, `never`, subqueries, and references followed in both
  directions.
- **A suspendable executor.** A query suspends to a bytes-only cursor and resumes exactly,
  releasing its snapshot at every chunk boundary — so a page held for an hour costs what one
  held for a millisecond does.
- **A schema language.** Files, namespaces, imports, a canonical form, per-predicate and
  whole-schema fingerprints, subset-containment compatibility, and `schema check` /
  `fingerprint` / `diff`.
- **Union types**, with **explicit append-only discriminants** — `{ num : int = 3 | text :
  string = 0 }`. A tag is written down rather than taken from the position, because a derived
  one renumbers the moment an alternative is inserted and every value already written then
  reads as a different alternative. Written and matched as `{alt = p}`, selected as `X.alt?`,
  and where the union is a leading key field, matching an alternative is a **seek** rather than
  a filter.
- **A wire protocol**, with a second implementation in C# that shares no code with the Rust
  one and a byte-for-byte golden test between the two encoders.
- **Parallel ingestion.** Many writers per database, behind per-key exclusion striped 64 ways.
- **A server**, a **client**, a **command-line tool**, and a **code-search site** built on
  nothing but the client.

### What is not in it

Stated because a missing feature discovered by a user is worse than one written down.

| Missing | What it means for you |
|---|---|
| **Authentication** | None, by design at this stage. The transport is the trust boundary: the server binds a Unix socket, TCP is opt-in per invocation, and access control belongs to a gateway in front |
| **`maybe` and `enum`** | Both are sugar over a union, which *is* there — but each needs a naming decision that enters the schema fingerprint, so both still parse and report themselves. Write the union out |
| **Stored derivation** | A derived predicate cannot be *declared*. Derived data is written by hand, which is what four predicates in the sample schema are |
| **Ingestion from files** | Facts arrive over the wire from a producer. The file format is defined and the pipeline is not wired to a command |
| **Arrays and sets** | A one-to-many is one fact per element |
| **`fjord write`, `db backup`/`restore`/`verify`, `completions`** | Named in the design, absent from the binary. A sealed database is a directory, so `tar` is the backup |
| **Per-predicate statistics** | Nothing feeds a selectivity heuristic, which is why the reorderer has none |
| **Per-stream flow control** | Bounded queues and per-connection backpressure in the meantime |
| **A resumable deadline** | A timeout unwinds terminally rather than handing back a cursor |

Two operational facts that are easy to meet and are not in that table because they are
properties of what *is* built:

- **A `Writable` database is never merged.** Trees are compacted at `finish`, so a long-lived
  ingest-then-query workflow pays unmerged-LSM seek cost until it is sealed — up to two orders
  of magnitude on a page seek. Seal before you measure read performance.
- **The interning lookup cache is a fixed budget per open database** (~256 MiB, two
  generations of 128 MiB) with no operator dial. It is measured at its ceiling at 18.3M facts
  and untested above that.

### Notes for anyone who has been tracking `main`

- **Unions landed (8.6), and nothing else moved with them.** The marker table gained `0x52`,
  *appended* — the eleven markers below it are unchanged, so every database already written is
  read by exactly the bytes that wrote it. The wire's descriptor and value tables gained a tag
  each, also appended, so an older peer meets one and says so rather than mis-reading what
  follows. `schemas/code.sigla` is deliberately untouched: a union there would move its
  fingerprint and the constants two .NET clients carry, and that is a flag day with nothing to
  do with unions working.
- **There is no built-in schema.** `fjord create` requires `--schema <file>`; a server carries
  no data schema of its own, and a database that embeds no schema copy is listed rather than
  served. `schemas/code.sigla` is a sample rather than a default.
- **`fjord shell` requires a database.** The embedded demo, and the `example/` corpus it was
  seeded from, are gone.
- **`fjord finish` used to seal against the tool's built-in schema** regardless of what the
  database embedded, which computed the content identity over misread rows for any database
  built against another schema. It reads the embedded copy now.
- The command-line tool moved to `crates/fjord-cli`, and `Connection::control` no longer takes
  a schema.
- **The .NET namespace is `Boxops.Fjord.Client`**, matching the package id — so
  `dotnet add package Boxops.Fjord.Client` is followed by `using Boxops.Fjord.Client;` and
  there is one name rather than two. The projects and the solution are renamed to match.
