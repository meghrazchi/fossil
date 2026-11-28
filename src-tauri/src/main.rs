// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 && matches!(args[1].as_str(), "--version" | "-V") {
        println!("fossil {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    if args.len() > 1 && args[1] == "mcp" {
        if args.len() > 2 {
            match args[2].as_str() {
                "status" => {
                    let statuses = fossil_mcp::check_status();
                    println!("Fossil MCP Client Configuration Status:\n");
                    for (target, is_configured, path) in statuses {
                        let status_str = if is_configured {
                            "✓ Configured"
                        } else {
                            "✗ Not Configured"
                        };
                        let path_str = path
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "N/A".to_owned());
                        println!(
                            "  {:<24} {:<18} ({path_str})",
                            target.display_name(),
                            status_str
                        );
                    }
                    println!("\nRun 'fossil mcp install <client>' to configure an assistant.");
                    return;
                }
                "install" => {
                    if let Some(client) = args.get(3) {
                        if let Some(target) = fossil_mcp::ClientTarget::parse(client) {
                            match fossil_mcp::install_client(target) {
                                Ok(msg) => println!("{msg}"),
                                Err(err) => eprintln!("Error: {err}"),
                            }
                        } else {
                            eprintln!("Unknown client '{client}'.");
                        }
                    } else {
                        eprintln!("Usage: fossil mcp install <client>");
                    }
                    return;
                }
                "uninstall" => {
                    if let Some(client) = args.get(3) {
                        if let Some(target) = fossil_mcp::ClientTarget::parse(client) {
                            match fossil_mcp::uninstall_client(target) {
                                Ok(msg) => println!("{msg}"),
                                Err(err) => eprintln!("Error: {err}"),
                            }
                        } else {
                            eprintln!("Unknown client '{client}'.");
                        }
                    } else {
                        eprintln!("Usage: fossil mcp uninstall <client>");
                    }
                    return;
                }
                _ => {}
            }
        }

        let read_only = args.iter().any(|a| a == "--read-only");
        let use_http = args.iter().any(|a| a == "--http");
        let policy = fossil_mcp::ServerSecurityPolicy::new(read_only, vec![]);
        let server = std::sync::Arc::new(fossil_mcp::McpServer::new(policy));

        if use_http {
            let addr_str = arg_value(&args, "--addr").unwrap_or_else(|| {
                let port = arg_value(&args, "--port").unwrap_or_else(|| "7742".to_owned());
                format!("127.0.0.1:{port}")
            });
            let bind_addr = match addr_str.parse() {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("Invalid HTTP bind address '{addr_str}': {e}");
                    std::process::exit(1);
                }
            };
            let options = fossil_mcp::HttpOptions {
                bind_addr,
                token: arg_value(&args, "--token"),
                allowed_hosts: vec![
                    "127.0.0.1".to_owned(),
                    "localhost".to_owned(),
                    "::1".to_owned(),
                ],
                allowed_origins: vec!["*".to_owned()],
            };
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            if let Err(e) = fossil_mcp::run_http_server(server, options, stop) {
                eprintln!("Fossil MCP HTTP error: {e}");
                std::process::exit(1);
            }
        } else if let Err(e) = fossil_mcp::run_stdio_server(server) {
            eprintln!("Fossil MCP error: {e}");
            std::process::exit(1);
        }
        return;
    }

    fossil_lib::run();
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}
