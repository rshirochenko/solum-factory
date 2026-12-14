//! Emit / check routing-config SMT-LIB for the design-by-contract gate.
//!
//! Usage:
//!   smt_routing_check emit-sat > routing.smt2
//!   smt_routing_check emit-unsat > unsat.smt2
//!   smt_routing_check check-rust

use std::process::ExitCode;

use router_core::{
    check_catalog_satisfiable, emit_routing_smtlib, emit_unsat_fixture_smtlib, FilterRequest,
    SatResult, StaticCatalog,
};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "check-rust".into());
    match cmd.as_str() {
        "emit-sat" => {
            print!(
                "{}",
                emit_routing_smtlib(&StaticCatalog, &FilterRequest::default())
            );
            ExitCode::SUCCESS
        }
        "emit-unsat" => {
            print!("{}", emit_unsat_fixture_smtlib());
            ExitCode::SUCCESS
        }
        "check-rust" => {
            match check_catalog_satisfiable(&StaticCatalog, &FilterRequest::default()) {
                SatResult::Sat => {
                    eprintln!("routing-config: sat (StaticCatalog covers all request classes)");
                    ExitCode::SUCCESS
                }
                SatResult::Unsat(problems) => {
                    eprintln!("routing-config: unsat");
                    for p in problems {
                        eprintln!("  - {}", p.detail);
                    }
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            eprintln!("usage: smt_routing_check <emit-sat|emit-unsat|check-rust> (got {other})");
            ExitCode::FAILURE
        }
    }
}
