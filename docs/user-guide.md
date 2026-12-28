# User guide

See the [README](../README.md#usage) for installation, CLI usage, operations, and units, or the [JSON-RPC reference](json-rpc.md) for the server protocol.

## Numbers and labels

`.5` and `0.5` mean the same thing. Use a single underscore between digits (`1_000.25`), or group thousands with commas or spaces (`1,000`, `1 000`). Use `2 _` or `2 * _` to multiply the previous answer by two.

You can label a calculation: `coffee: .5 * 4`, `Item 1: 500`, `Rent (march): 500`. `=` always assigns to the word before it, so `Q1 revenue = 1200` sets `revenue`. A label cannot contain a calculation: `x + 2: 7` is an error. Malformed numbers such as `1.5.2` and `1__000` are errors. Use `#` or `//` for notes containing numbers or operators.

Variable names may use letters of any alphabet: `håhå = 15`, `цена = 100`. After a name, `-`, `+` and `(` are part of the calculation, so close a label with `:` before them: `аренда: -500`.

A comment that starts with three or more dashes is a separator: `# ---` or `# --- Trip`. The TUI and the web editor draw it as a line across the text and the results, and show the source while the cursor is on it. Separators do not reset `total`.

## Keybindings (TUI)

The TUI supports **Vim** (default) and **Standard** modes. Press `Shift+Tab` to switch; mouse wheel and trackpad scrolling work in both.

### Vim Mode

#### Normal Mode

| Move | |
|-----|--------|
| `h` `j` `k` `l`, arrows | Left, down, up, right |
| `w` / `b` / `e` | Next word / previous word / word end |
| `0` / `$` | Line start/end |
| `gg` / `G` | First/last line |
| `PageUp/Down` | Scroll page |

| Edit | |
|-----|--------|
| `i` / `a` | Insert before/after the cursor |
| `I` / `A` | Insert at line start/end |
| `o` / `O` | New line below/above |
| `d` / `c` / `y` + a move | Delete / change / copy: `dw`, `c$`, `yG` |
| `dd` / `cc` / `yy` | The same for the whole line |
| `D` / `C` / `Y` | Delete / change to the line end, copy the line |
| `x` / `X` / `s` | Delete the character under / before the cursor, replace it |
| `v` / `V` | Select text / whole lines: any move extends the selection, then `d`, `c`, `y` or `p`; `o` goes to its other end, `Esc` cancels |
| `p` / `P` | Paste after/before the cursor |
| `J` | Join lines |
| `u` / `Ctrl+r` | Undo / redo |

| Other | |
|-----|--------|
| `Ctrl+s` | Save |
| `Ctrl+o` | Documents: open, save as, rename, delete |
| `Ctrl+n` | Clear document |
| `R` | Refresh rates |
| `W` / `N` / `H` / `M` | Toggle wrap / line numbers / header / centered column |
| `?` / `F1` | Help |
| `F12` | Toggle debug |
| `Shift+Tab` | Switch to Standard mode |
| `q` | Quit |

`p` pastes the last text deleted or copied in Normal or Visual mode, also into another document. `y` also copies to the system clipboard. To paste from it, use your terminal's own paste key, in any mode.

Copying uses `pbcopy`, `wl-copy`, `xclip` or `xsel`. Over SSH, or without them, numr asks the terminal to copy (OSC 52), which some terminals do not support.

#### Insert Mode

| Key | Action |
|-----|--------|
| `Esc` / `Ctrl+[` | Return to Normal mode |
| Type | Insert text |
| `Backspace` / `Delete` | Delete char backward/forward |
| `Option+Backspace` / `Ctrl+w` | Delete previous word |
| `Cmd+Backspace` / `Ctrl+u` | Delete to line start |
| `Enter` | New line |
| `Arrows` / `PageUp/Down` | Navigate |
| `Home` / `End` | Line start/end |
| `Ctrl+s` | Save |
| `Ctrl+r` | Refresh rates |

### Standard Mode

Direct input without modal switching.

| Key | Action |
|-----|--------|
| Type | Insert text directly |
| `Arrow keys` | Move cursor |
| `Home` / `End` | Line start/end |
| `PageUp/Down` | Scroll page |
| `Ctrl+a` / `Ctrl+e` | Line start/end |
| `Ctrl+g` | Go to first line |
| `Backspace` / `Delete` | Delete char |
| `Option+Backspace` / `Ctrl+w` | Delete previous word |
| `Cmd+Backspace` / `Ctrl+u` | Delete to line start |
| `Ctrl+k` | Delete to line end |
| `Enter` | New line |
| `Ctrl+z` / `Ctrl+y` | Undo / redo |
| `Option+z` | Toggle wrap |
| `Ctrl+l` / `Ctrl+h` | Toggle line numbers/header |
| `Alt+m` | Toggle the centered column |
| `?` / `F1` | Toggle help |
| `Ctrl+s` | Save |
| `Ctrl+r` | Refresh rates |
| `Ctrl+n` | Clear document |
| `Ctrl+o` | Documents: open, save as, rename, delete |
| `Shift+Tab` | Switch to Vim mode |
| `Ctrl+q` | Quit |

Wrap mode places results on the final expression row, ignoring trailing comments. The footer groups currency and unit totals separately, using the current exchange rates.

### Documents

`Ctrl+o` opens the documents popup. It lists the start document (the one numr opened, marked `(start)`) and the named documents in the `docs/` folder of the config directory, newest first, each with its totals and age; `●` marks the open one. The footer shows the name of an open named document.

| Key | Action |
|-----|--------|
| Type | Filter by name |
| `Up` / `Down` | Select |
| `Enter` | Open the selected document, or create one named as the filter |
| `Ctrl+s` | Save the open document under a new name |
| `Ctrl+r` | Rename the selected document |
| `Ctrl+d` | Delete the selected document (asks `y`/`n` first) |
| `Ctrl+n` | Create an empty document named as the filter |
| `Esc` | Leave a prompt, or close the popup |

Nothing is overwritten: save as, create, and rename refuse a name that is already taken, and a failed operation leaves the files as they were. Before another document replaces one with unsaved changes, the popup asks whether to save (`s`) or discard (`d`) them, or cancel (`Esc`); with `autosave_on_quit` enabled the changes are saved without asking. A document that cannot be read is not opened, and the current one stays open.

The start document cannot be renamed or deleted from the popup; deleting the open named document drops its unsaved changes and returns to the start document. Set `[preferences] delete_without_confirmation = true` to delete without the question. Names cannot contain `/` or `\` or start with a dot.

## Configuration

Native config, rate cache, and the default document live in the OS config directory:

| Platform | Directory |
|----------|-----------|
| Linux | `$XDG_CONFIG_HOME/numr/`, or `~/.config/numr/` if unset |
| macOS | `~/Library/Application Support/numr/` |

`numr` opens `default.numr` there unless `[files] default_path` overrides it. A command-line file argument takes precedence over both. TUI settings persist automatically when toggled.

Example `config.toml` (omit `default_path` to keep the default document):

```toml
[preferences]
keybinding_mode = "vim"   # "vim" or "standard"
wrap_mode = false
show_line_numbers = false
show_header = false
centered = false          # On a terminal wider than 100 columns, center the interface
# decimals = 4          # Optional display precision, 0–28 decimal places
# autosave_on_quit = true  # Save on quit instead of asking (TUI only)
# delete_without_confirmation = true  # Delete from the documents popup without asking (TUI only)
# open_at_end = true       # Open on an empty line after the last calculation (TUI only)
# insert_escape = "jk"     # Typed within a second, also leaves Vim Insert mode (TUI only)

[files]
default_path = "~/Documents/calculations.numr"

[api]
fiat_rates_url = "https://open.er-api.com/v6/latest/USD"
# fiat_rates_fallback_url = "https://allratestoday.com/api/open/latest/USD"  # Optional, off by default; see "Fiat fallback source"
crypto_rates_url = "https://api.coingecko.com/api/v3/simple/price"

[api.keys]
coingecko_api_key = "your-key-here"

[crypto]                # Optional extra cryptocurrencies; see "Configured cryptocurrencies"
HYPE = "hyperliquid"
XEQM = { id = "xeqm-labs", aliases = ["exiom"] }
```

The TUI, `numr-cli`, and the JSON-RPC server all read the `[api]` section (URLs, fallback, keys); the TUI and `numr-cli` read `[crypto]`; the `[files]` section is TUI-only. CoinGecko API key header (demo vs pro) is selected automatically based on the URL host.

### Saving on quit

By default the TUI asks whether to save when you quit with unsaved changes. Set `[preferences] autosave_on_quit = true` to save the document and quit without the prompt, so the next launch reopens your calculations. If saving fails or the original file could not be loaded, the TUI asks before quitting. As with manual saves, avoid editing the same file in another program at the same time. Clearing the document with `Ctrl+n` and then quitting saves the empty document.

### Recovering unsaved text

While a document has unsaved changes, the TUI keeps a copy of them next to it, updated within a second: `.trip.numr.unsaved` for `trip.numr`. If numr crashes, is killed or loses its terminal, the changes are back when you open the document again. The file itself is not touched until you save: undo returns to the saved text, and numr asks on quit even with `autosave_on_quit`. Saving or discarding the changes removes the copy.

### Opening at the end

By default the TUI opens a saved document with the cursor on the first line. Set `[preferences] open_at_end = true` to open it on an empty line after the last calculation, ready for the next one. When numr adds that line, one empty line at the end is not written on save, so opening and saving leaves the file unchanged. Blank lines you saved at the end are kept as they are, and when the document already ends with one, the cursor goes there instead of adding another.

### Display precision

Set `[preferences] decimals = 4` to display `152/150` as `1.0133` in the TUI, CLI/REPL, and JSON-RPC `display` strings. This only rounds presentation: stored values, variables, and subsequent calculations keep their full precision. JSON-RPC `value` retains its legacy format (`"1.01"` in this example), not the configured display precision or a guarantee of full stored precision.

Explicit precision applies to numbers, percentages, units, and currencies; binary and hexadecimal output are unchanged. Small values may display as zero. Omit `decimals` for the default formatting (two places for ordinary numbers, currency-specific precision, and the small-number fallback). By default, displayed currency amounts below 1 keep four significant digits, up to eight decimal places, so a price such as `$0.01697` does not collapse to `$0.02`. This is presentation only: JSON-RPC `value` keeps its legacy format. Values outside 0–28 are invalid config.

By contrast, `round(x, n)` changes the value, rounding to 0–28 decimal places with midpoint-to-even rounding; `round(x)` rounds to an integer.

Web integrations can set presentation precision with `WasmEngine.set_decimal_places(4)` and reset it with `WasmEngine.set_decimal_places(undefined)`. They do not read native config; the separate web frontend owns its settings and persistence.

### Currencies

Built-in currencies (see the README table) accept their symbol, code, and aliases in any case: `$100`, `100 usd`, `100 dollars`.

Every other ISO 4217 fiat code the fiat source publishes also works, written as the **exact uppercase code**: `500 THB in EUR`, `1000 HUF + 5 eur`. Such a code is used only where the word has no other meaning, so existing documents keep their results:

- lowercase spellings are not currencies (`1 thb` is still an unknown name);
- units win: `CUP` and `cup` are both the volume unit, so `1 CUP in L` is `0.24 L`;
- variables and constants win: after `MAD = 7`, `2 MAD` is `14`.

These currencies have no built-in default rate: they convert once live rates are loaded from the cache or the fiat source.

#### Configured cryptocurrencies

Any coin listed on CoinGecko can be added in the `[crypto]` section of `config.toml`: the key is the code you type, the value is the CoinGecko API id (the "API id" shown on the coin's CoinGecko page), optionally with extra aliases:

```toml
[crypto]
HYPE = "hyperliquid"
XEQM = { id = "xeqm-labs", aliases = ["exiom"] }
```

Then `1 hype in usd`, `100 usd in XEQM`, and `1 exiom in eur` work in the TUI and `numr-cli`, and their prices are fetched with the other crypto rates. Like built-in currencies, configured codes and aliases work in any case. Codes are 2 to 12 letters or digits starting with a letter. Nothing already in numr changes meaning:

- a code that is already a currency, unit, function, or keyword is skipped with a warning (`BTC`, `KM`);
- an alias with another meaning is skipped with a warning; the rest of the entry still works;
- variables still win: after `hype = 3`, `2 hype` is `6`.

Configured coins have no default rate: they convert once live prices are loaded. Each document's engine holds its own list, so nothing is shared between engines; web pages register coins on their own engine with `WasmEngine.register_crypto`.

The `[crypto]` section is read only by the TUI and `numr-cli`. numr.cc and the desktop app do not know these coins, so a document that uses them shows errors there.

### Exchange rates

Native adapters explicitly load and share `rates.json` in the config directory, with a 1-hour expiry and atomic cache replacement. A cache written before a currency was added to numr or to `[crypto]` is treated as missing, so new currencies get live rates right away. Rates are fetched only for documents that name a currency outside comments; plain math never touches the network. Fiat rates are refreshed after an hour; when a document names a cryptocurrency, rates are refreshed after 10 minutes:

- **TUI**: Loads the cache; while the document names a currency and the rates are too old for it, refreshes them in the background without blocking the event loop, retrying failures after a minute. The footer shows the age of the rates (`rates 3m ago`); `R` in Vim Normal mode and `Ctrl+r` elsewhere still refresh on demand.
- **CLI/REPL**: Loads the cache, then fetches right before the first input that names a currency when the cached rates are too old for it; a long REPL session refreshes them the same way.
- **JSON-RPC server**: Loads the cache at startup; network access occurs only through `reload_rates`.

Without usable cached or fetched rates, the engine uses built-in defaults, not live rates. `Engine::new()` itself performs no filesystem or network I/O; web integrations supply rates separately.

Default sources are [open.er-api.com](https://open.er-api.com) for fiat and [CoinGecko](https://www.coingecko.com/en/api) for crypto. See [architecture](architecture.md) for rate data flow and embedding contracts.

#### Fiat fallback source

`[api] fiat_rates_fallback_url` is an optional second fiat source that the TUI, `numr-cli`, and the JSON-RPC server contact only when `fiat_rates_url` fails (network error, non-2xx status, or an empty `rates` object). It is unset by default: no fallback host is contacted unless you add the setting. Any endpoint that returns the same `{ "rates": { "EUR": 0.92, ... } }` shape with USD as the base works.

When the fallback is used, the status line warns that rates came from the fallback source together with the primary error. Currencies the fallback does not cover are simply absent, so conversions involving them fail until the primary source recovers; the fallback never fills them in with stale or default values. If both sources fail, the primary error is reported and cached rates (if any) stay in use.

Example, using a keyless ECB reference-rate feed (a project of the contributor who added this setting; numr is not affiliated with it):

```toml
[api]
fiat_rates_fallback_url = "https://allratestoday.com/api/open/latest/USD"
```

Coverage limitation of this example: it serves the ECB reference table, about 30 currencies (EUR, GBP, JPY, CHF, CNY, INR, and the other ECB-quoted currencies). It does not include RUB, KZT, UAH, or AED, so those conversions are unavailable while the fallback is in use. Any other same-shape endpoint can be configured instead.
