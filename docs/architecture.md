# Architecture

This document describes the component boundaries and the interfaces intended for reuse. The main rule is simple: calculation semantics live in `numr-core`; frontends own presentation and I/O policy.

## Component Map

```mermaid
flowchart LR
    subgraph Native["Native adapters"]
        CLI["numr-cli<br/>CLI · REPL · JSON-RPC"]
        TUI["numr-tui<br/>Ratatui application"]
    end

    subgraph Browser["numr-web (separate repository)"]
        Views["web · numr-desktop (Tauri) · custom element"]
        BrowserEditor["NumrEditor<br/>CodeMirror buffer · gutters · keymap"]
        Session["NumrSession"]
        Rates["RatesService"]
        CoreWasm["numr-core WASM"]
        EditorWasm["numr-editor WASM"]
        Views --> BrowserEditor
        BrowserEditor --> Session
        Views --> Rates
        Session --> CoreWasm
        Session --> EditorWasm
        Rates --> Session
    end

    subgraph Rust["Shared Rust workspace"]
        Core["numr-core"]
        Editor["numr-editor"]
        Catalog["language and currency catalog"]
        Core --> Catalog
        Editor --> Catalog
    end

    CLI --> Core
    TUI --> Core
    TUI --> Editor
    CoreWasm --> Core
    EditorWasm --> Editor
```

### `numr-core`

`numr-core` owns parsing, evaluation, values, units, currencies, grouped totals, exchange-rate graph semantics, and shared language metadata. It has no UI dependency. In `eval`, `mod` walks the syntax tree, `ops` holds the operators, and `functions` the built-in functions; `totals` sums a document. The native `[api]` and `[crypto]` config sections are defined here too, so the CLI and the TUI read them the same way.

`Engine::new()` is deterministic and has no filesystem or network side effects. Native adapters explicitly call `load_rates_from_cache`, `save_rates_to_cache`, and optional `fetch` APIs. Browser adapters inject rates with the WASM `apply_rates` boundary.

The main evaluation surfaces are:

- `eval`: evaluate and append one stateful line.
- `eval_preview`: evaluate against a cloned context without changing document history.
- `evaluate_document`: clear existing state, evaluate a complete document, and return a `DocumentResult` containing lines, grouped totals, and sorted user variables.
- `append_lines`: append multiple lines to existing state without clearing it.

`LineResult` records the input, value, continuation-consumption state, and whether the line is a display-only aggregate. Continuations only consume the preceding successful value when their evaluation succeeds. Aggregate queries do not feed later totals. Both evaluation and preview select the same
AST (including continuation-first parsing and fuzzy fallback), then derive implicit
answer/total references from its value expressions. Comments, discarded prose,
assignment names, function names, and conversion targets do not count as reads.
A bare `total` AST remains display-only even with trailing comments or parentheses.
The current total is computed lazily only when the selected AST reads it.

The parser applies fixed resource checks before Pest or the recursive evaluator receives input: 16 KiB per expression, 256 operation tokens, 128 parenthesis levels, and leading labels of at most 128 characters. Adapters may impose tighter transport limits before calling the core.

Failures cross the core boundary as typed errors:

- `ParseError` describes syntax and parser resource limits.
- `EvalError` describes checked arithmetic, division, operands, variables, functions, and conversions.
- `RateError` describes rate validation, network responses, and cache/filesystem failures.

`DecimalPlaces` is the validated 0–28 display-precision type shared by native
configuration, Rust callers, and the WASM boundary. `DisplayOptions` carries an
optional precision; omission preserves the existing formatting rules. JavaScript
numbers are checked for finiteness and an integer value before conversion to this
type. Formatting never changes stored values or calculation precision.

The evaluator uses checked Decimal operations on user-controlled paths so invalid or extreme input becomes a `Value::Error` instead of a process panic. Physical quantities have one representation, `CompoundUnit`, for both simple and derived units; conversion and grouped totals do not branch through a legacy unit model.

`catalog` is the source of truth for `BUILTIN_FUNCTIONS`, `KEYWORDS`, `MATH_CONSTANTS`, `ANSWER_ALIASES`, and `currency_catalog()`. The editor and web rate provider consume this metadata rather than maintaining independent language tables.

The currency registry is immutable: the built-in `CURRENCIES` (parsed with their symbols and aliases) and the ISO 4217 codes in `ISO_FIAT_CODES` (`Currency::Iso`). ISO codes are not part of the grammar: `500 THB` parses as `500 × THB`, and evaluation resolves `THB` to one unit of the currency only when it is not a variable or constant, while the parser has already given units precedence. Conversion targets try built-in currencies, units, and then ISO codes. Rate tables and caches resolve codes with `Currency::from_code`.

Cryptocurrencies from the `[crypto]` config are engine-scoped extensions, not registry entries: `Engine::register_crypto` adds a code and aliases to that engine only (`crypto` module), and the value is a `Currency::Configured(CryptoCode)` that carries its code inline, so nothing global is mutated or leaked and independent engines (for example in WASM) stay independent. They resolve after variables, constants, and ISO codes, and the engine's rate cache accepts rates under their codes. The engine knows nothing about providers: adapters map codes to CoinGecko ids in `FetchConfig::extra_coingecko_ids` (`crypto::apply_crypto_config` does both for a native config), and highlighting receives the spellings through `numr_editor::Names`.

### `numr-editor`

`numr-editor` owns UI-agnostic semantic tokenization and small UTF-8 text primitives such as character-to-byte index conversion. It does not own an editable buffer or document state. Native and WASM frontends supply their known variable names to `tokenize_with_variables` when they need semantic variable highlighting. Labels are recognized by `numr_core::parser::label_len`, the rule the parser itself uses, and `separator_title` recognizes separator comments, so every frontend agrees on both.

### `numr-cli`

`numr-cli` adapts the core to one-shot expressions, files, stdin, a REPL, and a JSON-RPC server. It explicitly loads the filesystem rate cache. Ordinary CLI modes fetch rates lazily, right before the first input that names a currency, when the shared refresh policy finds the cached rates too old for it; server mode remains offline until a client calls `reload_rates`.

The JSON-RPC parser/validator/dispatcher is independent of stdin/stdout, which keeps protocol tests on the same path as production. See [json-rpc.md](json-rpc.md) for the wire contract.

### `numr-tui`

`numr-tui` owns the document buffer, cursor/viewport state, keybindings, configuration, persistence, and terminal lifecycle. The core and editor remain unaware of Ratatui. `keys` maps keys to actions, with the bindings every mode shares in one place, and `rates` runs the background worker, `clipboard` copies to the system clipboard, and `recovery` keeps a locked copy of unsaved text next to its document. Preferences live only in `App::config`. Inside `app`, `document` holds the lines and their results, `view` the cursor and scrolling, `history` undo and redo, `operators` the Vim operators, register, Visual mode and paste, `operations` opens, saves and renames documents, and `popup` drives the documents popup.

Named documents are managed in two layers that know nothing about keys or popups. `documents::Library` lists, creates, renames, and deletes `*.numr` files in one folder; it never overwrites a document (new files are written privately and linked into place, renames link the new name before removing the old one) and leaves the folder unchanged when an operation fails. `App` builds the document operations on top (`open_document`, `create_document`, `save_document_as`, `rename_document`, `delete_document`): operations that replace the open document take `UnsavedChanges::Refuse` or `Discard`, a load error keeps the current document open, and the open document cannot be deleted.

The main loop is event-driven. It redraws after input and state changes, or while the rate-loading indicator is animated; static status messages schedule one wakeup for expiry instead of running a frame loop. Document evaluation consumes the core `Engine::evaluate_document` / `DocumentResult` contract and refreshes a frontend-owned cached render state containing formatted results, errors, variable names, totals, and result widths, and the renderer limits widget work to visible content.

Documents and configuration use same-directory atomic replacement after flushing and syncing the temporary file. Ratatui owns raw mode and the alternate screen through `DefaultTerminal`; a small RAII session adds and restores mouse capture, bracketed paste, keyboard enhancement, and cursor visibility across normal exits and errors, and a panic hook does the same for crashes.

Wrapped layout delegates measurement to Ratatui `Paragraph`. Results anchor to the final wrapped row of the executable expression; comments have their own wrap boundary and cannot move the result. Cursor placement alone uses private cell metadata because it must resolve grapheme and terminal-cell positions.

Rate refreshes use one long-lived background thread with one current-thread Tokio runtime. Requests are coalesced while a fetch is active, so repeated refresh input does not create overlapping runtimes or HTTP work. The event loop requests a refresh on its own when the refresh policy finds the rates too old for the currencies the document names; its wakeup timer follows the policy and also advances the footer's rate-age label.

The engine collects `RateNeeds` during its existing expression walk, independently of syntax highlighting. The native adapters share `RefreshState`, which records when rates arrived or failed to and asks a pure `RefreshPolicy` when these needs require a refresh. Fiat and crypto have separate maximum ages (1 hour and 10 minutes); scheduling and fetching stay in the adapters.

### `numr-web`

`numr-web` is a separate Git repository, not a submodule. For compatible local and CI builds it is checked out at `numr/numr-web`, next to `numr/crates`.

`NumrSession` is the stable JavaScript adapter around generated bindings. It owns WASM payload parsing and exposes plain JavaScript document results, totals, variable names, tokens, currency metadata, and rate application. Views do not parse generated WASM JSON directly.

`RatesService` is the single browser policy for rate cache age, provider requests, timeouts, concurrent fiat/crypto loading, partial-provider success, coalesced refreshes, and cleanup. It obtains crypto provider IDs from the core currency catalog.

`NumrEditor` is the only browser editor implementation. It owns the CodeMirror document/history, standard platform keymap, visible-range semantic decorations, optional line numbers, result anchoring, wrapping, and scrolling. It calls `NumrSession` for whole-document evaluation and tokenization; it does not introduce a JavaScript parser. The standalone site and the numr-desktop Tauri shell use the same application entrypoint, while the native custom element is a thin Shadow DOM shell around the same editor controller.

Safe token DOM/range mapping and WASM module loading are shared modules. A failed WASM import is removed from the loader cache so a later attempt can recover.

Bun locally bundles CodeMirror into the committed standalone and custom-element entrypoints. There are no runtime CDN dependencies. The npm package file list contains the self-contained custom element, TypeScript declarations, and both generated WASM packages under `pkg/core` and `pkg/editor`.

## Rate Data Flow

```mermaid
sequenceDiagram
    participant Adapter as CLI/TUI/RatesService
    participant Cache as Native file or localStorage
    participant Provider as Fiat/Crypto providers
    participant Engine as numr-core Engine

    Adapter->>Cache: Explicit cache read
    alt usable cache
        Cache-->>Adapter: rates
    else missing or expired
        Adapter->>Provider: bounded refresh
        Provider-->>Adapter: validated rates
        Adapter->>Cache: best-effort atomic/persistent write
    end
    Adapter->>Engine: apply_raw_rates / apply_rates
```

The core decides how rates form conversion paths. Adapters decide when and where to load or persist them.

## Build Boundaries

The workspace MSRV is Rust 1.89. Native release builds use `opt-level = 3`, LTO, one codegen unit, stripping, and aborting panics. Web build entrypoints override the release optimization level to `z`, and `wasm-pack` applies `wasm-opt -Oz`.

WASM compatibility is checked explicitly for both crates:

```bash
cargo check --locked -p numr-core --target wasm32-unknown-unknown --no-default-features --features wasm
cargo check --locked -p numr-editor --target wasm32-unknown-unknown --no-default-features --features wasm
cargo check --locked -p numr-core --target wasm32-unknown-unknown --all-features
```

The separate web CI checks out both repositories into the required sibling layout, installs the frozen Bun lockfile, runs JavaScript and real-browser tests, checks the desktop entrypoints, rebuilds both WASM packages and browser entrypoints with `--locked`, and fails if generated bindings or asset-version stamps differ from committed files.

## Dependency Direction

Keep dependencies pointing inward:

1. Views depend on frontend adapters.
2. Frontend adapters depend on `numr-core`/`numr-editor` public interfaces.
3. `numr-editor` may consume core catalogs but not frontend state.
4. `numr-core` must not depend on CLI, TUI, browser, or desktop concerns.
5. Filesystem, network, terminal, and DOM side effects stay at explicit adapter boundaries.

When adding a cross-frontend feature, extend the core document/catalog contract first, then keep each adapter thin.
