//! `feldspar report access` (TODO-security-monitoring SM10.6): see
//! [`sc_cli::report`], which holds the parsing, the query and the text.

use sc_cli::{DbConfig, connect_catalog};
use sc_error::Result;

pub(crate) async fn report_command(args: &[String]) -> Result<()> {
    let (db, rest) = DbConfig::extract(args)?;
    // Refused before the database is opened.
    let parsed = sc_cli::report::parse_report(&rest)?;
    if let Some(source) = db.source() {
        eprintln!("feldspar: database configured from {source}");
    }
    let catalog = connect_catalog(&db).await?;
    // stdout is the report: no SQL echo in it.
    sc_log::set_log_sql(false);
    let report = sc_cli::report::access_report(&catalog, &parsed).await?;
    if parsed.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
    } else {
        print!("{}", sc_cli::report::render_text(&report));
    }
    Ok(())
}
