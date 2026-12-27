//! `overdrive` — the command-line client.
//!
//! This binary is a thin boundary layer: it parses args, configures logging
//! and error reporting, and hands off to library crates. Error handling
//! uses `eyre` + `color-eyre` here because this is a binary boundary; the
//! libraries below return typed `thiserror` enums.
//!
//! Per `crates/overdrive-cli/CLAUDE.md`, the argv surface lives in the
//! `overdrive_cli::cli` library module so integration tests can invoke
//! `Cli::try_parse_from(...)` in-process, without spawning `overdrive`
//! as a subprocess.

#![allow(clippy::expect_used)] // `expect` is the correct shape at bin boundaries.
#![allow(clippy::print_stdout)] // Operator-facing CLI output is the intended use of stdout.
#![allow(clippy::print_stderr)] // Error output on failing subcommands is the intended use of stderr.

use clap::Parser;
use color_eyre::eyre::Result;
use overdrive_cli::cli::Cli;
use overdrive_cli::commands::deploy::DeployResourceOutput;
use overdrive_cli::commands::workload::DeleteStreamEnd;
use tracing_subscriber::EnvFilter;

fn main() -> Result<()> {
    color_eyre::install().expect("color-eyre installs once at startup");

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .compact()
        .init();

    let cli = Cli::parse();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("building the Tokio runtime cannot fail here");

    runtime.block_on(run(cli))
}

/// Raises the soft `RLIMIT_NOFILE` to the hard limit and returns the soft limit
/// read back (ADR-0363). A refused raise logs a warning and the read-back value
/// stands; a failed read-back ends `serve` with the error.
fn raise_nofile_soft_to_hard() -> Result<u64> {
    use nix::sys::resource::{Resource, getrlimit, setrlimit};

    let (soft, hard) = getrlimit(Resource::RLIMIT_NOFILE)
        .map_err(|e| color_eyre::eyre::eyre!("read RLIMIT_NOFILE: {e}"))?;
    if soft < hard
        && let Err(e) = setrlimit(Resource::RLIMIT_NOFILE, hard, hard)
    {
        tracing::warn!(soft, hard, error = %e, "raising the soft RLIMIT_NOFILE to the hard limit was refused");
    }
    let (soft, _hard) = getrlimit(Resource::RLIMIT_NOFILE)
        .map_err(|e| color_eyre::eyre::eyre!("read back RLIMIT_NOFILE: {e}"))?;
    Ok(soft)
}

// The `run` function is a clap-style dispatch table: one match arm per
// subcommand, each arm dispatching to a library handler and rendering
// its typed output. The arms are intentionally inlined rather than
// extracted into per-command helpers — splitting them would obscure the
// 1-1 correspondence between argv shape and handler call. Slice 03 step
// 03-01 added the `--detach` branch to `Job::Submit`, taking the body
// past the 100-line clippy default.
// mutants::skip — thin binary dispatcher; tested via library-level acceptance tests per CLAUDE.md (no subprocess)
#[allow(clippy::too_many_lines)]
async fn run(cli: Cli) -> Result<()> {
    use overdrive_cli::cli::{
        ClusterCommand, Command, JobCommand, NodeCommand, RouteCommand, WorkloadCommand,
    };

    match cli.command {
        Command::Cluster(ClusterCommand::Status) => {
            let config_path = default_config_path();
            let args = overdrive_cli::commands::cluster::StatusArgs { config_path };
            let out = overdrive_cli::commands::cluster::status(args).await?;
            print!("{}", overdrive_cli::render::cluster_status(&out));
            Ok(())
        }
        Command::Deploy { spec, detach } => {
            // Slice 03 step 03-02 — IsTerminal auto-detach lane
            // selection per architecture.md §6 + DESIGN [D5]:
            //
            //   stream = !detach && stdout_is_terminal
            //
            // | --detach | TTY?  | Accept                 | Lane     |
            // |----------|-------|------------------------|----------|
            // | set      | any   | application/json      | Detached |
            // | unset    | true  | application/x-ndjson  | Streaming|
            // | unset    | false | application/json      | Detached |
            //
            // Reference class: `docker run`, `nomad job run`, every
            // Unix-tradition CLI tool. The `RealStdoutTerminal` probe
            // is the production source of the IsTerminal bit — it
            // defers to `std::io::IsTerminal::is_terminal(&stdout())`.
            // The `should_stream` pure function is the SSOT for the
            // dispatch decision; the Tier-1 acceptance test at
            // `tests/acceptance/submit_pipe_autodetect.rs` exercises
            // it directly with fake probes.
            let config_path = default_config_path();
            let args = overdrive_cli::commands::deploy::DeployArgs { spec, config_path };
            let probe = overdrive_cli::commands::deploy::RealStdoutTerminal;
            let stream = overdrive_cli::commands::deploy::should_stream(
                detach,
                overdrive_cli::commands::deploy::StdoutTerminalProbe::is_terminal(&probe),
            );
            // One dispatch for both document kinds: a workload document takes
            // the streaming or detached lane as before; a Route document is a
            // one-shot POST whatever the lane.
            match overdrive_cli::commands::deploy::deploy_resource(args, stream).await {
                Ok(DeployResourceOutput::WorkloadStreaming(out)) => {
                    // The streaming summary already includes the
                    // operator-facing block — print it verbatim.
                    print!("{}", out.summary);
                    if out.exit_code == 0 {
                        Ok(())
                    } else {
                        // Convergence failed — exit with the workload's
                        // kernel-observed exit code from the terminal
                        // `Failed` event.
                        std::process::exit(out.exit_code);
                    }
                }
                Ok(DeployResourceOutput::WorkloadDetached(out)) => {
                    print!("{}", overdrive_cli::render::workload_submit_accepted(&out));
                    Ok(())
                }
                Ok(DeployResourceOutput::Route(out)) => {
                    print!("{}", overdrive_cli::render::route_deploy_accepted(&out));
                    Ok(())
                }
                Err(err) => {
                    eprint!("{}", overdrive_cli::render::cli_error(&err));
                    let code = overdrive_cli::render::cli_error_to_exit_code(&err);
                    std::process::exit(code);
                }
            }
        }
        Command::Tunnel { workload, port, alloc } => {
            let config_path = default_config_path();
            let args =
                overdrive_cli::commands::tunnel::TunnelArgs { workload, port, alloc, config_path };
            match overdrive_cli::commands::tunnel::tunnel(
                args,
                tokio::io::stdin(),
                tokio::io::stdout(),
            )
            .await
            {
                Ok(()) => Ok(()),
                Err(err) => {
                    eprintln!("overdrive tunnel: {err}");
                    std::process::exit(1);
                }
            }
        }
        Command::Job(JobCommand::Stop { id }) => {
            let config_path = default_config_path();
            let args = overdrive_cli::commands::deploy::StopArgs { id, config_path };
            match overdrive_cli::commands::deploy::stop(args).await {
                Ok(out) => {
                    print!("{}", overdrive_cli::render::workload_stop_accepted(&out));
                    Ok(())
                }
                Err(err) => {
                    eprint!("{}", overdrive_cli::render::cli_error(&err));
                    Err(color_eyre::eyre::eyre!("workload stop failed"))
                }
            }
        }
        Command::Route(RouteCommand::Withdraw { id }) => {
            // SCAFFOLD: true — the handler and renderer are RED scaffolds.
            let config_path = default_config_path();
            let args = overdrive_cli::commands::route::WithdrawRouteArgs { id, config_path };
            match overdrive_cli::commands::route::withdraw(args).await {
                Ok(out) => {
                    print!("{}", overdrive_cli::render::route_withdrawn(&out));
                    Ok(())
                }
                Err(err) => {
                    eprint!("{}", overdrive_cli::render::cli_error(&err));
                    let code = overdrive_cli::render::cli_error_to_exit_code(&err);
                    std::process::exit(code);
                }
            }
        }
        Command::Workload(WorkloadCommand::Restart { id }) => {
            let config_path = default_config_path();
            let args = overdrive_cli::commands::workload::RestartArgs { id, config_path };
            match overdrive_cli::commands::workload::restart(args).await {
                Ok(out) => {
                    print!("{}", overdrive_cli::render::workload_restart_accepted(&out));
                    Ok(())
                }
                Err(err) => {
                    eprint!("{}", overdrive_cli::render::cli_error(&err));
                    let code = overdrive_cli::render::cli_error_to_exit_code(&err);
                    std::process::exit(code);
                }
            }
        }
        Command::Workload(WorkloadCommand::Delete { id, volumes, detach }) => {
            let config_path = default_config_path();
            let args = overdrive_cli::commands::workload::DeleteArgs { id, volumes, config_path };
            let outcome = if detach {
                overdrive_cli::commands::workload::delete_detached(args).await.map(|out| {
                    print!("{}", overdrive_cli::render::workload_delete_accepted(&out));
                })
            } else {
                let id = args.id.clone();
                overdrive_cli::commands::workload::delete_streaming(args, |event| {
                    print!("{}", overdrive_cli::render::workload_delete_event(event));
                })
                .await
                .map(|end| match end {
                    DeleteStreamEnd::Deleted => {}
                    DeleteStreamEnd::StillDeleting => {
                        print!("{}", overdrive_cli::render::workload_delete_still_deleting(&id));
                    }
                })
            };
            match outcome {
                Ok(()) => Ok(()),
                Err(err) => {
                    eprint!("{}", overdrive_cli::render::cli_error(&err));
                    let code = overdrive_cli::render::cli_error_to_exit_code(&err);
                    std::process::exit(code);
                }
            }
        }
        Command::Workload(WorkloadCommand::Describe { id }) => {
            let config_path = default_config_path();
            let args = overdrive_cli::commands::workload::DescribeArgs { id, config_path };
            match overdrive_cli::commands::workload::describe(args).await {
                Ok(out) => {
                    print!("{}", overdrive_cli::render::workload_describe(&out));
                    Ok(())
                }
                Err(err) => {
                    eprint!("{}", overdrive_cli::render::cli_error(&err));
                    Err(color_eyre::eyre::eyre!("workload describe failed"))
                }
            }
        }
        Command::Node(NodeCommand::List) => {
            let config_path = default_config_path();
            let args = overdrive_cli::commands::node::ListArgs { config_path };
            let out = overdrive_cli::commands::node::list(args).await?;
            print!("{}", overdrive_cli::render::node_list(&out));
            Ok(())
        }
        Command::Serve {
            bind,
            data_dir,
            gateway_address,
            gateway_certified_key_id,
            gateway_certificate_chain,
            gateway_private_key,
            node_config,
        } => {
            let bind_addr = bind
                .parse()
                .map_err(|e| color_eyre::eyre::eyre!("invalid --bind address `{bind}`: {e}"))?;
            let data_dir = data_dir.unwrap_or_else(default_data_dir);
            // Operator config dir is the canonical write target for
            // the trust triple — must equal what `default_config_path`
            // resolves to on the read side, so `serve` and `deploy`
            // share the same file (`fix-cli-cannot-reach-control-plane`).
            let config_dir = overdrive_cli::commands::cluster::default_operator_config_dir();
            let args = overdrive_cli::commands::serve::ServeArgs {
                bind: bind_addr,
                data_dir,
                config_dir,
                node_config,
                gateway_address,
                gateway_certified_key_id,
                gateway_certificate_chain,
                gateway_private_key,
            };
            let nofile_soft = raise_nofile_soft_to_hard()?;
            let handle = overdrive_cli::commands::serve::run(args, nofile_soft).await?;
            tracing::info!(endpoint = %handle.endpoint(), "control plane listening");

            // The process-lifetime owner lives in the library
            // (`commands::serve_lifetime`); the binary only binds the
            // production signal source and clock and maps the typed outcome
            // to the process exit status.
            let signals = overdrive_cli::commands::serve_lifetime::OsServeSignals::install()
                .map_err(|e| color_eyre::eyre::eyre!("install SIGINT/SIGTERM handlers: {e}"))?;
            let lifetime = overdrive_cli::commands::serve_lifetime::ServeLifetime::new(
                signals,
                std::sync::Arc::new(overdrive_host::SystemClock),
            );
            let exit = lifetime.run(handle).await?;
            let code = exit.exit_code();
            if let overdrive_cli::commands::serve_lifetime::ServeExit::SharedGuestNetworkFailStop {
                request,
                ..
            } = exit
            {
                let err = overdrive_cli::http_client::CliError::SharedGuestNetworkFailStop { request };
                eprint!("{}", overdrive_cli::render::cli_error(&err));
            }
            if code != 0 {
                // A non-zero outcome exits without runtime/task teardown so
                // teardown cannot extend the fail-stop outer bound.
                std::process::exit(code);
            }
            Ok(())
        }
        other => {
            // Remaining subcommands (Job, Cluster::Upgrade) still
            // land in later Phase 1 steps. Log and exit 0 so smoke-tests
            // keep working.
            tracing::warn!(command = ?other, "command not yet wired");
            Ok(())
        }
    }
}

/// Default operator config path per ADR-0010 / ADR-0014 / ADR-0019
/// and whitepaper §8: `~/.overdrive/config` (single `.overdrive`
/// segment). Resolves the base directory from `$OVERDRIVE_CONFIG_DIR`
/// first, then `$HOME`, then `.` as a last resort; the `.overdrive`
/// segment and `config` filename are appended exactly once by the
/// shared helper. Both `$OVERDRIVE_CONFIG_DIR` and `$HOME` are BASE
/// directories — callers do not pre-suffix with `.overdrive`.
///
/// The CLI binary resolves this once; library tests always pass an
/// explicit path. Delegates to
/// `overdrive_cli::commands::cluster::default_operator_config_path`
/// so the read side of the CLI computes the same canonical path as
/// the write side (`serve::run` + `write_trust_triple`) — the two
/// sites previously drifted (`fix-overdrive-config-path-doubled`).
/// `serve` is the sole cert-minting site in Phase 1 per
/// `fix-remove-phase-1-cluster-init` (#81).
fn default_config_path() -> std::path::PathBuf {
    overdrive_cli::commands::cluster::default_operator_config_path()
}

/// Default data directory per ADR-0013 §5 — XDG `data_dir()/overdrive`.
/// Falls back to `./overdrive` if `$XDG_DATA_HOME` and `$HOME` are
/// both unset (this is a bin-layer concern; library tests always pass
/// an explicit `data_dir`).
fn default_data_dir() -> std::path::PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return std::path::PathBuf::from(xdg).join("overdrive");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return std::path::PathBuf::from(home).join(".local/share/overdrive");
    }
    std::path::PathBuf::from("./overdrive")
}
