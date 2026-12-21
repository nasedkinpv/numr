//! numr-cli - Command-line calculator
//!
//! Usage:
//!   numr-cli "300$ in rub"           # Single expression
//!   echo "100 + 50" | numr-cli       # Pipe mode
//!   numr-cli -f calculations.txt     # File mode
//!   numr-cli -i                      # Interactive REPL
//!   numr-cli --server                # JSON-RPC server mode

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::{CommandFactory, Parser};
use numr_core::refresh::{RateNeeds, RefreshPolicy};
use numr_core::{DisplayOptions, Engine, FetchConfig, Value};

/// Fetches exchange rates lazily: only before evaluating text that names a currency,
/// and only when the shared refresh policy says the loaded rates are too old for it.
struct RateRefresher {
    fetch: FetchConfig,
    policy: RefreshPolicy,
    updated_at: Option<Instant>,
    last_failure: Option<Instant>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl RateRefresher {
    fn new(fetch: FetchConfig, cache_age: Option<u64>) -> Self {
        let updated_at =
            cache_age.and_then(|age| Instant::now().checked_sub(Duration::from_secs(age)));
        Self {
            fetch,
            policy: RefreshPolicy::default(),
            updated_at,
            last_failure: None,
            runtime: None,
        }
    }

    fn due(&self, engine: &Engine, needs: RateNeeds) -> bool {
        self.policy.next_check_for_snapshot(
            needs,
            engine.rate_snapshot(),
            self.updated_at.map(|at| at.elapsed()),
            self.last_failure.map(|at| at.elapsed()),
        ) == Some(Duration::ZERO)
    }

    fn ensure_fresh(&mut self, engine: &mut Engine, needs: RateNeeds) -> bool {
        if !self.due(engine, needs) {
            return false;
        }
        if self.runtime.is_none() {
            match tokio::runtime::Runtime::new() {
                Ok(runtime) => self.runtime = Some(runtime),
                Err(error) => {
                    eprintln!("Warning: failed to start the rate fetcher: {error}");
                    self.last_failure = Some(Instant::now());
                    return false;
                }
            }
        }
        let Some(runtime) = &self.runtime else {
            return false;
        };
        match runtime.block_on(numr_core::fetch_rates_with_config(&self.fetch)) {
            Ok(result) => match engine.apply_raw_rates(&result.rates) {
                Ok(_) => {
                    self.updated_at = Some(Instant::now());
                    self.last_failure = None;
                    if let Err(error) = engine.save_rates_to_cache(&result.rates) {
                        eprintln!("Warning: failed to persist the exchange-rate cache: {error}");
                    }
                    if let Some(warning) = result.warning {
                        eprintln!("Warning: {warning}");
                    }
                    return true;
                }
                Err(error) => {
                    self.last_failure = Some(Instant::now());
                    eprintln!("Warning: rejected exchange rates: {error}");
                }
            },
            Err(error) => {
                self.last_failure = Some(Instant::now());
                eprintln!("Warning: {error}");
            }
        }
        false
    }
}

#[derive(Parser, Debug)]
#[command(name = "numr-cli", version)]
#[command(about = "A natural language calculator", long_about = None)]
struct Args {
    /// Expression to evaluate
    expression: Option<String>,

    /// Read expressions from file
    #[arg(short, long, value_name = "FILE")]
    file: Option<PathBuf>,

    /// Interactive REPL mode
    #[arg(short, long)]
    interactive: bool,

    /// JSON-RPC server mode (reads from stdin, writes to stdout)
    #[arg(long)]
    server: bool,

    /// Show aligned "input = result" output (default for -f file mode)
    #[arg(short, long)]
    verbose: bool,

    /// Show running total
    #[arg(short, long)]
    total: bool,
}

fn main() -> io::Result<()> {
    let args = Args::parse();
    let (settings, warning) = numr_cli::config::load_settings();
    let options = settings.display;
    if let Some(warning) = warning {
        eprintln!("Warning: {warning}");
    }

    let mut engine = Engine::new();
    let cache_age = match engine.load_rates_from_cache_with_age() {
        Ok(age) => age,
        Err(error) => {
            eprintln!("Warning: failed to load the exchange-rate cache: {error}");
            None
        }
    };

    // Server mode uses deterministic defaults plus an explicitly loaded cache. Clients can request
    // a network refresh through `reload_rates` when they need one.
    if args.server {
        numr_cli::server::run_server_with_settings(&mut engine, settings)?;
        return Ok(());
    }

    // Rates are fetched lazily, right before the first input that names a currency.
    let mut rates = RateRefresher::new(settings.fetch, cache_age);

    // Determine input source
    // File mode defaults to verbose (aligned output), everything else to quiet
    if let Some(expr) = &args.expression {
        // Single expression mode
        eval_and_print(&mut engine, &mut rates, expr, !args.verbose, options);
    } else if let Some(path) = &args.file {
        // File mode — verbose by default
        let content = std::fs::read_to_string(path)?;
        // Keep one rate snapshot across the file. Replay only after a successful refresh.
        let mut document = engine.evaluate_document(&content);
        let needs = engine.rate_needs();
        if rates.ensure_fresh(&mut engine, needs) {
            document = engine.evaluate_document(&content);
        }
        for line in document.lines {
            print_evaluated(&line.input, &line.value, false, options);
        }
    } else if args.interactive {
        // Interactive REPL
        run_repl(&mut engine, &mut rates, options)?;
    } else if !io::stdin().is_terminal() {
        // Pipe mode (stdin is not a tty)
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            let line = line?;
            eval_and_print(&mut engine, &mut rates, &line, !args.verbose, options);
        }
    } else {
        Args::command().print_help()?;
        println!();
        std::process::exit(1);
    }

    // Show total if requested
    if args.total {
        let sum = engine.sum();
        println!("─────────────");
        println!("Total: {}", sum.format_with_options(options));
    }

    Ok(())
}

fn eval_and_print(
    engine: &mut Engine,
    rates: &mut RateRefresher,
    input: &str,
    quiet: bool,
    options: DisplayOptions,
) {
    // Avoid parsing twice while all rates are fresh or retries are paused.
    if rates.due(engine, RateNeeds::ALL) {
        rates.ensure_fresh(engine, engine.line_rate_needs(input));
    }
    let result = engine.eval(input);
    print_evaluated(input, &result, quiet, options);
}

fn print_evaluated(input: &str, result: &Value, quiet: bool, options: DisplayOptions) {
    if quiet {
        if !result.is_empty() {
            println!("{}", result.format_with_options(options));
        }
    } else {
        let result_str = result.format_with_options(options);
        if result_str.is_empty() {
            println!("{input}");
        } else {
            // Pad input to align results
            let padding = 40usize.saturating_sub(input.len());
            println!("{}{:>width$} = {}", input, "", result_str, width = padding);
        }
    }
}

fn run_repl(
    engine: &mut Engine,
    rates: &mut RateRefresher,
    options: DisplayOptions,
) -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    println!("numr - Natural Language Calculator");
    println!("Type expressions to calculate. Press Ctrl+D to exit.\n");

    loop {
        print!("> ");
        stdout.flush()?;

        let mut line = String::new();
        if stdin.lock().read_line(&mut line)? == 0 {
            // EOF
            println!();
            break;
        }

        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // Special commands
        match line.to_lowercase().as_str() {
            "quit" | "exit" => break,
            "clear" => {
                engine.clear();
                println!("Cleared.");
                continue;
            }
            "total" | "sum" => {
                println!("Total: {}", engine.sum().format_with_options(options));
                continue;
            }
            "help" => {
                print_help();
                continue;
            }
            _ => {}
        }

        eval_and_print(engine, rates, line, true, options);
    }

    Ok(())
}

fn print_help() {
    println!(
        r#"
Commands:
  help     Show this help
  clear    Clear all variables and history
  total    Show sum of all results
  quit     Exit the REPL

Examples:
  10 + 20              Basic arithmetic
  20% of 150           Percentage calculation
  tax = 15%            Variable assignment
  100 + tax            Use variable
  $100 in eur          Currency conversion
  2 hours + 30 min     Unit arithmetic
  2 km in miles        Unit conversion
"#
    );
}
