<p align="center">
  <img src="docs/images/icon.png" width="112" alt="Relink icon">
</p>

<h1 align="center">Relink</h1>

<p align="center">
  A small, native database client for macOS, written in Rust with
  <a href="https://www.gpui.rs">gpui</a>.<br>
  SQLite · PostgreSQL · MySQL · SQL Server
</p>

![The SQL editor with query results below it](docs/images/sql-editor.jpg)

## Features

### Browse and edit data

![A filtered, sorted table with two edited cells and one row marked for deletion](docs/images/table-editing.jpg)

- **Edit in place.** Changes are highlighted, then saved together in a single transaction. If one
  fails, none are written. Editing needs a primary key.
- **Sort and filter on the server**, so both apply to the whole table. Further rows load as you scroll.
- **Inspect large values** in a dedicated editor: multi-line text, JSON formatting, a date picker,
  and hex or image previews for BLOBs.
- **Follow foreign keys.** Select a cell such as `customer_id` and open the row it points to.
- **Copy** a selection as TSV, CSV, JSON, Markdown or SQL `INSERT`s, or **export** the result to a
  CSV, JSON or SQL file.
- **Jump anywhere** with <kbd>⌘</kbd> <kbd>P</kbd>: tables and views of open connections, tabs, and commands.
- **Explore the structure** in the object tree: columns, indexes, foreign keys, constraints, views,
  triggers and more, depending on the database. Every table has a DDL view.

### Write SQL

![Autocomplete suggesting the columns of an aliased table](docs/images/autocomplete.jpg)

- **Autocomplete** for keywords, functions, schemas, tables and columns. It understands aliases,
  subqueries and CTEs, and can expand `SELECT *` into a column list.
- **Run** the statement at the cursor, the selection, or a whole script with one result tab per statement.
- **Edit comfortably:** find and replace, toggle comments, and indent several lines at once.
- **Open and save `.sql` files.** Unsaved changes are marked on the tab.
- **Cancel** a running query without losing the connection.
- **Control transactions** by turning auto-commit off, then committing or rolling back from the toolbar.
- **Search the query history** of each connection. Open tabs and their SQL come back on the next launch.

### Connect safely

<p align="center">
  <img src="docs/images/new-connection.jpg" width="820" alt="The form for a new PostgreSQL connection">
</p>

- **Passwords stay in the macOS Keychain**, never in the configuration files.
- **Environment labels** (DEV, TEST, STAGING, PROD) appear in the tree and on tabs. On PROD,
  statements that modify data ask for confirmation first.
- **Read-only connections** block statements that modify data and turn off table editing.
- **SSH tunnels** use the system `ssh`, so `~/.ssh/config` aliases, `ProxyJump` and ssh-agent work.
- **TLS** for server databases. PostgreSQL and MySQL also support a custom CA and client certificates.
- **SQL Server** needs no ODBC driver. Sign in with a SQL Server login, a Windows account (NTLM) or
  Kerberos. Named instances are supported.

## Getting started

There are no prebuilt downloads yet, so you build Relink from source. You need:

- macOS 12 or later
- A recent stable [Rust](https://rustup.rs) toolchain
- Xcode, because gpui compiles its Metal shaders during the build

```bash
git clone https://github.com/ahmetsarac/relink.git
cd relink
cargo run --release
```

### Build the app bundle

The bundle script also needs `rsvg-convert` to render the icon:

```bash
brew install librsvg
scripts/bundle.sh
```

This creates `target/bundle/Relink.app`. macOS ties Keychain access to the app's signature, so an
ad-hoc signed build may ask for permission again after each rebuild. To avoid that, create a local
signing identity once, before bundling:

```bash
scripts/create-signing-identity.sh
```

To sign with your own certificate, set `RELINK_SIGN_IDENTITY` when you run `scripts/bundle.sh`.

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| <kbd>⌘</kbd> <kbd>N</kbd> | New connection |
| <kbd>⌘</kbd> <kbd>T</kbd> | New SQL editor |
| <kbd>⌘</kbd> <kbd>P</kbd> | Find a table, view or tab; type `>` for commands |
| <kbd>⌘</kbd> <kbd>O</kbd> | Open a `.sql` file |
| <kbd>⌘</kbd> <kbd>S</kbd> | Save the SQL file (<kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>S</kbd>: save as) |
| <kbd>⌘</kbd> <kbd>W</kbd> | Close tab |
| <kbd>⌘</kbd> <kbd>1</kbd>…<kbd>9</kbd> | Go to tab |
| <kbd>⌘</kbd> <kbd>↵</kbd> | Run the selection or the statement at the cursor |
| <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>↵</kbd> | Run all statements |
| <kbd>⌘</kbd> <kbd>.</kbd> | Stop the running query |
| <kbd>⌃</kbd> <kbd>Space</kbd> | Show completions |
| <kbd>⌘</kbd> <kbd>Y</kbd> | Query history |
| <kbd>⌘</kbd> <kbd>R</kbd> | Refresh the table, or run the query |
| <kbd>⌘</kbd> <kbd>F</kbd> | Find and replace in the editor, or go to the table filter |
| <kbd>⌘</kbd> <kbd>/</kbd> | Comment or uncomment the selected lines |
| <kbd>⇥</kbd> / <kbd>⇧</kbd> <kbd>⇥</kbd> | Indent or outdent the selected lines |
| <kbd>⇧</kbd> <kbd>↵</kbd> | Open the cell in the value editor |
| <kbd>⌘</kbd> <kbd>↵</kbd> on a foreign key cell | Open the related row |
| <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>C</kbd> | Copy with headers |
| <kbd>⌘</kbd> <kbd>B</kbd> | Show or hide the sidebar |
| <kbd>⌘</kbd> <kbd>,</kbd> | Settings |

## Where your data lives

Relink keeps its files in `~/Library/Application Support/dev.relink.app/`:

| File | Contents |
| --- | --- |
| `connections.json` | Connections, without passwords |
| `history.jsonl` | Queries you have run |
| `session.json` | Open tabs, including their SQL, and the window layout |
| `settings.json` | Preferences |

## Known limitations

- Each SQL tab has its own session, but the tree and the table tabs of a connection share one.
  Opening a folder waits while a large table is loading on the same connection.
- SSH tunnels need a key or ssh-agent; password login is not supported.
- For PostgreSQL and MySQL, the strictest TLS mode (verifying the certificate and host name) does not
  work through an SSH tunnel.
- Some PostgreSQL types, such as arrays and ranges, appear as a type name instead of a value.
- Windows account login has not been tested against SQL Server running on Windows, and Azure SQL has
  not been tested with a real account.

## Development

```bash
cargo run
cargo test
```

The tests need no database server. [ROADMAP.md](ROADMAP.md) (in Turkish) has the full feature list,
what is deliberately left out, and Docker commands for test databases.

| Path | Contents |
| --- | --- |
| `src/main.rs` | Window, tabs, menus and app-wide shortcuts |
| `src/db/` | The `DbDriver` trait, one driver per database, connection pool and SSH tunnel |
| `src/sidebar.rs` | Connections and the object tree |
| `src/table_tab.rs`, `src/query_tab.rs` | Table and SQL tabs |
| `src/data_grid.rs`, `src/code_editor.rs`, `src/text_input.rs` | Widgets, built directly on gpui without a UI library |
| `src/completion.rs` | SQL autocomplete |
| `src/storage.rs`, `src/secrets.rs` | Files on disk and Keychain access |
| `vendor/tiberius/` | Patched SQL Server driver; see [PATCHES.md](vendor/tiberius/PATCHES.md) |
