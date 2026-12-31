//! What `feldspar`, `feldspar --help` and `feldspar COMMAND --help` print.
//!
//! One text, [`usage`], and a command's own help is cut out of it
//! ([`command_help`]), so the two cannot disagree. The text is laid out in
//! blocks: a line indented by exactly two spaces starts one, and every line
//! indented further belongs to it.

use std::fmt::Write as _;

/// The whole usage summary.
#[allow(clippy::too_many_lines)]
pub(crate) fn usage() -> String {
    let mut out = String::new();
    let _ = writeln!(out, "feldspar — usage:");
    let _ = writeln!(
        out,
        "  feldspar --version   the version, git commit and build time of this binary"
    );
    let _ = writeln!(
        out,
        "  feldspar version --json  the same as JSON, with the database schema it brings
                           (what a release tree's RELEASE.json holds)"
    );
    let _ = writeln!(
        out,
        "  feldspar setup [--server | --dev] [--help for the rest]"
    );
    let _ = writeln!(out, "  feldspar serve [database flags] [server flags]");
    let _ = writeln!(
        out,
        "  feldspar runner --socket PATH   start administrators' sessions (terminals, agent
                           commands, unsafe modules' scripts) for a server whose
                           `runner` names PATH; the feldspar-runner service"
    );
    let _ = writeln!(
        out,
        "  feldspar seccomp-profile   the seccomp profile for running the Docker image"
    );
    let _ = writeln!(
        out,
        "  feldspar build-app SUBDOMAIN [database flags] [--file-store NAME=PATH]"
    );
    let _ = writeln!(
        out,
        "  feldspar api add-query --app SUBDOMAIN [--api MOUNT] --name NAME"
    );
    let _ = writeln!(
        out,
        "                        [--method GET] --path /sub/path [--min-role N] \
         [--description TEXT]"
    );
    let _ = writeln!(
        out,
        "                        [--param name:type[,name:type…]]…"
    );
    let _ = writeln!(
        out,
        "                        [--language sql|javascript|python] --code TEXT|@FILE \
         (or --sql)"
    );
    let _ = writeln!(
        out,
        "  feldspar api list-queries --app SUBDOMAIN [--api MOUNT]"
    );
    let _ = writeln!(
        out,
        "  feldspar api remove-query --app SUBDOMAIN [--api MOUNT] --name NAME"
    );
    let _ = writeln!(
        out,
        "  feldspar check run [--app SUBDOMAIN] [--checklist NAME] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar check list [--app SUBDOMAIN] [--checklist NAME] [database flags]"
    );
    let _ = writeln!(out, "  feldspar migrate [status] [database flags]");
    let _ = writeln!(out, "  feldspar get-cfg [KEY] [--json] [database flags]");
    let _ = writeln!(
        out,
        "  feldspar set-cfg KEY [VALUE] [database flags]   (no VALUE: read it from stdin)"
    );
    let _ = writeln!(
        out,
        "  feldspar set-cfg --json [database flags] < settings.json   (several keys, one transaction)"
    );
    let _ = writeln!(out, "  feldspar set-cfg --unset KEY [database flags]");
    let _ = writeln!(
        out,
        "  feldspar agent eval SUITE [--model provider/model] [--strong P/M] [--cheap P/M]"
    );
    let _ = writeln!(
        out,
        "                            [--task NAME]… [--out DIR] [--keep] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar i18n extract|lint|check [--domain core|admin|builder|analytics] [--locale TAG]"
    );
    let _ = writeln!(
        out,
        "  feldspar i18n lint [PATH…]          in an application's project too: its own src/"
    );
    let _ = writeln!(
        out,
        "  feldspar i18n translate --domain NAME --locale TAG [--provider NAME] [--model NAME]"
    );
    let _ = writeln!(
        out,
        "  feldspar i18n translate --instance --locale TAG [--provider NAME] [--model NAME]"
    );
    let _ = writeln!(out, "                          [database flags]");
    let _ = writeln!(
        out,
        "  feldspar auth token --app SUBDOMAIN (--email EMAIL | --admin | --role NAME)"
    );
    let _ = writeln!(
        out,
        "                      [--format playwright|netscape] [--out PATH] [--url ORIGIN]"
    );
    let _ = writeln!(
        out,
        "                      [--base-domain DOMAIN] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar mcp-token create --label TEXT (--email EMAIL | --admin) [--expires-in-days N]"
    );
    let _ = writeln!(out, "                      [--allow-all]");
    let _ = writeln!(
        out,
        "                      [--allow-create|--no-allow-create] [--allow-edit|--no-allow-edit]"
    );
    let _ = writeln!(out, "                      [--allow-drop|--no-allow-drop]");
    let _ = writeln!(out, "                      [--checklists none|append|full]");
    let _ = writeln!(
        out,
        "                      [--allow-triggers|--no-allow-triggers]"
    );
    let _ = writeln!(
        out,
        "                      [--allow-applications|--no-allow-applications]"
    );
    let _ = writeln!(
        out,
        "                      [--allow-modules|--no-allow-modules]"
    );
    let _ = writeln!(
        out,
        "                      [--url ORIGIN] [--name NAME] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar mcp-token create --label TEXT --email EMAIL --routes-only [--expires-in-days N]"
    );
    let _ = writeln!(
        out,
        "                      (module routes only, as a user of any role)"
    );
    let _ = writeln!(
        out,
        "  feldspar llm list|set-provider|set-model|set-default|test … [database flags]"
    );
    let _ = writeln!(
        out,
        "                      (LLM providers and their models; `feldspar llm` for details)"
    );
    let _ = writeln!(
        out,
        "  feldspar trigger approve-system|revoke-system NAME [database flags]"
    );
    let _ = writeln!(
        out,
        "                      (approve a trigger's current code to run as system)"
    );
    let _ = writeln!(out, "  feldspar mcp-token list [--json] [database flags]");
    let _ = writeln!(
        out,
        "  feldspar build-agent --server URL [--token-file PATH] [--workspace DIR]"
    );
    let _ = writeln!(out, "                      [--insecure-http] [--once]");
    let _ = writeln!(
        out,
        "                      (or the token in FELDSPAR_BUILD_TOKEN)"
    );
    let _ = writeln!(out, "  feldspar mcp-token revoke ID [database flags]");
    let _ = writeln!(
        out,
        "  feldspar api-token create --app SUBDOMAIN --label TEXT (--email EMAIL | --admin)"
    );
    let _ = writeln!(
        out,
        "                      [--expires-in-days N] [--url ORIGIN] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar api-token list [--app SUBDOMAIN] [--json] [database flags]"
    );
    let _ = writeln!(out, "  feldspar api-token revoke ID [database flags]");
    let _ = writeln!(
        out,
        "  feldspar add-user EMAIL --role ROLE [--password [VALUE] | --random-password] \
         [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar modify-user EMAIL [--role ROLE] [--password [VALUE] | --random-password] \
         [--disabled|--enabled] \
         [--reset-second-factor] [database flags]"
    );
    let _ = writeln!(out, "  feldspar delete-user EMAIL [database flags]");
    let _ = writeln!(out, "  feldspar user find PSEUDONYM [database flags]");
    let _ = writeln!(
        out,
        "  feldspar user end-sessions USER|PSEUDONYM [--revoke-tokens] [--json] [database flags]
      sign the account out of every server against the database at once"
    );
    let _ = writeln!(
        out,
        "  feldspar report access --user USER|PSEUDONYM --since TIME [--until TIME] \
         [--table T] [--limit N] [--json] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar report access --table T --row ID [--since TIME] [--until TIME] \
         [--limit N] [--json] [database flags]"
    );
    let _ = writeln!(out, "  feldspar role list [--json] [database flags]");
    let _ = writeln!(
        out,
        "  feldspar role add NAME --level N [--description TEXT] [database flags]"
    );
    let _ = writeln!(out, "  feldspar role delete NAME [database flags]");
    let _ = writeln!(out, "  feldspar app list [--json] [database flags]");
    let _ = writeln!(
        out,
        "  feldspar app triggers (add|remove|list) --app SUBDOMAIN [NAME...] [--json] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar app tables (add|remove|list) --app SUBDOMAIN [TABLE...] [--json] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar app api-tables (add|remove|list) --app SUBDOMAIN [TABLE...] [--json] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar app disable|enable SUBDOMAIN [--reason TEXT] [--json] [database flags]
      answer every request to the application with 503, or serve it again"
    );
    let _ = writeln!(
        out,
        "  feldspar app read-only SUBDOMAIN --on|--off [--reason TEXT] [--json] [database flags]
      answer every request that could write (not GET, HEAD or OPTIONS) with 503"
    );
    let _ = writeln!(
        out,
        "  feldspar route disable|enable SUBDOMAIN ROUTE [--reason TEXT] [--json] [database flags]
      answer one path of the application, and every path below it, with 503"
    );
    let _ = writeln!(
        out,
        "  feldspar module install --local DIR [--python] [--grant-read PATH]... [--grant-write PATH]..."
    );
    let _ = writeln!(
        out,
        "                          [--grant-net HOST]... [--grant-env VAR]... [--setting KEY=VALUE]..."
    );
    let _ = writeln!(
        out,
        "                          [--force] [--json] [--modules-dir DIR] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar module grant NAME (--read|--write|--net|--env) VALUE [--revoke] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar module configure NAME KEY=VALUE... [database flags]"
    );
    let _ = writeln!(out, "  feldspar module list [--json] [database flags]");
    let _ = writeln!(out, "  feldspar module remove NAME [database flags]");
    let _ = writeln!(
        out,
        "  feldspar send-email --to ADDR --subject TEXT [database flags] < body"
    );
    let _ = writeln!(
        out,
        "  feldspar backup FILE|- [--password [P]] [--access-records] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar backup --everything FILE|- [--password [P]] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar backup --structure-only FILE|- [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar restore FILE [--password [P]] [database flags] [server flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar restore --everything FILE [--with-host-settings] [--password [P]] \
         [database flags] [server flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar registry list [KIND] | get ENTRY [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar registry put ENTRY [--plan] [--yes] [--allow-destructive] [database flags] \
         < value.json"
    );
    let _ = writeln!(
        out,
        "  feldspar registry delete ENTRY… [--plan] [--yes] [--allow-destructive] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar sync link URL [--branch B] [--subdirectory DIR] | unlink | status | pull \
         [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar sync commit -m MSG [KEY…] [--keep-mine KEY]… [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar sync discard KEY… | deploy [--plan] [--yes] [--allow-destructive] \
         [--full-backup] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar sync deploy --from FILE.zip [--plan] [--yes] [--allow-destructive] \
         [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar sync branch [NAME] [--create] [database flags]"
    );
    let _ = writeln!(
        out,
        "  feldspar demo analytics [--replace] [database flags]"
    );
    let _ = writeln!(out, "  feldspar cmdstan status [--cmdstan DIR]");
    let _ = writeln!(
        out,
        "  feldspar cmdstan install [--version V] [--dir D] [--jobs J]"
    );
    let _ = writeln!(
        out,
        "  feldspar cmdstan warm [--cmdstan DIR] [--stan-cache-dir DIR] [--family F]... [--list]"
    );
    let _ = writeln!(
        out,
        "  feldspar python check [--url URL | --offline] [--python-dir PATH] [--python-bin PATH] \
         [--import MODULE]..."
    );
    out.push('\n');
    let _ = writeln!(
        out,
        "  database (or the DATABASE_URL / PG* environment variables):"
    );
    let _ = writeln!(
        out,
        "    --database-url URL   full connection string (takes precedence)"
    );
    let _ = writeln!(
        out,
        "    --db-host H  --db-port N  --db-user U  --db-password P  --db-name D"
    );
    let _ = writeln!(
        out,
        "    --sqlite PATH        use a SQLite file as the primary database instead \
         (or FELDSPAR_SQLITE);"
    );
    let _ = writeln!(
        out,
        "                         it is created if it is not there"
    );
    out.push('\n');
    let _ = writeln!(
        out,
        "  configuration file (used for whatever the flags and environment leave unset):"
    );
    let _ = writeln!(
        out,
        "    --environment NAME   which [environments.NAME] section to connect with \
         (or FELDSPAR_ENV);"
    );
    let _ = writeln!(
        out,
        "                         naming one makes it outrank DATABASE_URL / PG*"
    );
    let _ = writeln!(
        out,
        "    --config PATH        read this file instead of searching (or FELDSPAR_CONFIG)"
    );
    for path in sc_config_file::search_paths() {
        let _ = writeln!(out, "                         searched: {}", path.display());
    }
    out.push('\n');
    let _ = writeln!(
        out,
        "  setup: makes this machine an instance — development (you run `feldspar serve`;
       the configuration in your own config directory) or production (a
       `feldspar` system account and a systemd or OpenRC service; the
       configuration in /etc/feldspar) — over SQLite or PostgreSQL, local
       (installed if need be) or remote. --server is production with a local
       PostgreSQL and --dev is development with SQLite, both asking nothing;
       otherwise what the flags leave open is asked. --dry-run prints the plan.

  build-app: builds one application and prints the bundler's output.

  api: adds, lists and removes an application's custom SQL queries. A query is
       validated by preparing it, so one that will not prepare is refused with
       the database's own message and nothing is stored; adding or removing one
       rewrites the application's generated client. A parameter is written
       `name:type`, or `name:type?` when the caller may leave it out. Every
       query has a minimum role, and it is **admin** unless --min-role says
       otherwise: raw SQL does not go through the row layer, so ownership
       formulae do not filter what it returns.

  get-cfg / set-cfg: the settings an admin edits in Settings, from a terminal.
       They are rows in the primary database, so these commands need the database
       and nothing else — no running server, no session. `get-cfg KEY` prints that
       value alone, ready to capture (`port=$(feldspar get-cfg smtp_port)`);
       `get-cfg` with no key prints every declared setting as `key=value`, one per
       line, with secrets shown as the redaction the admin UI shows — name a
       secret's key to see it in full. `set-cfg` takes the value from the command
       line, or from stdin when there is none, which is how a multi-line PEM block
       is set: `feldspar set-cfg ssl_certificate < fullchain.pem`. The value is
       checked against the key's declared type before it is written, so
       `set-cfg smtp_port yes` is a message rather than a stored string. Nothing
       is restarted: when a setting takes effect is the setting's own business.

  auth token: starts a session for a user and writes the cookies a browser
       would have got, so a script can screenshot the screens behind the
       sign-in page. It writes to the database the server uses, so it needs the
       database flags or environment the server is started with, and no running
       server; it never migrates that database. It asks no password: holding
       the database is more authority than any password buys. Say who the
       session is for with --email EMAIL, with --admin (the first enabled admin user) or
       with --role NAME (the first user holding that role — the error lists the
       roles when the name is not one). The session can do exactly what that
       account can. The default file is .feldspar-session.json, Playwright's
       storageState; --format netscape writes a cookies.txt for curl instead.
       Both are written 0600 — a session file is a password. In the IDE's
       terminal, which is not given the database, use the `view_app` MCP tool.

  mcp-token: mints, lists and revokes the bearer tokens the administration MCP
       server (POST /mcp) accepts — the same tokens Settings → Development
       mints. A token runs as an administrator: name one with --email, or
       --admin for the first enabled one. Each of the seven grants has a flag and its --no-
       form; one left out is granted. --allow-all also grants every grant a
       later version adds, stored on the token, and --no-allow-… still takes
       single ones out (--allow-all --no-allow-drop). The secret is printed
       once, alone on stdout; the id to revoke it by and the `claude mcp add`
       line go to stderr. Turn the server on with `set-cfg mcp_enabled true`.

  api-token: mints, lists and revokes the API tokens an application's users
       call its API with (Authorization: Bearer fsat_…), as themselves. A user
       mints their own on the application; this mints one for somebody: any
       role will do, since the application's access settings and its tables'
       rules decide what the token may do. The application must have API tokens
       turned on in its Security settings. The secret is printed once, alone on
       stdout; the id to revoke it by goes to stderr.

  add-user / modify-user: create an account, or change one's role or password,
       straight in the database — the way back in for an admin who has forgotten
       their password on a server with no SMTP to send a reset link. ROLE is a
       role name (admin) or number (1). A password is never needed on the command
       line: leave --password out of add-user, or give it no value, and it is
       asked for without echo. Without a terminal, --password with no value reads
       one line of stdin, and add-user with no --password is refused — stdin is
       never read unless --password asks for it, so a `while read` loop over a
       file cannot hand its next line in as a password. --random-password
       generates one and prints it once on stdout. A password starting with -- is
       written --password=VALUE.
       modify-user --disabled stops an account signing in (and ends its
       sessions) without deleting it; --enabled gives it back.
       modify-user --reset-second-factor turns off the account's two-factor
       authentication (for a lost phone and lost recovery codes) and ends its
       sessions.

  delete-user: deletes an account. The last enabled admin cannot be deleted
       or disabled, here or anywhere else.

  user find: prints the user a security event's `account` (an `h:…`
       pseudonym) names, by its id or by the email typed at a sign-in. Only
       this installation's database can say: docs/SECURITY_EVENTS.md.

  report access: the access records (who read which row, once an hour per
       row, account and way) of one account, or of one row, on a table that
       keeps them. USER is an email, an account id (also a deleted account's)
       or an `h:…` pseudonym; TIME is 2026-01-31 or 2026-01-31T09:00:00Z.
       Hours whose reads were not all recorded are listed as INCOMPLETE.
       --json is a stable shape (`format`: 1), for a subject access request
       or a monitoring tool. Reading them is a security event.

  role: lists, adds and deletes roles. --level is the role's number, 1 (admin)
       to 100 (public); a lower number is more privileged. A built-in role, or
       one a user still holds, cannot be deleted.

  backup: writes everything this installation has to FILE, as the zip
       Settings → Backup downloads with every box ticked but SSL / TLS: the
       certificate, its key and the names it covers belong to this machine.
       The file's directory must exist; a FILE already there is replaced only
       once the new one is complete. A FILE of - writes the zip to stdout
       instead, with no temporary file (feldspar backup - | aws s3 cp - …).
       --password P, or the FELDSPAR_BACKUP_PASSWORD environment variable,
       encrypts every entry with AES-256 (WinZip AES), which 7-Zip and other
       standard tools open with the same password; --password with no value
       asks for it. A password on the command line is visible to other users
       of the machine (ps) — prefer the prompt or the variable.
       --access-records includes the access records (who read which row of the
       tables that keep them), which are left out otherwise: they are
       personal data.
       --everything writes the whole instance, for `restore --everything` to
       bring back as it was: also the TLS settings and certificates, the
       access records, every setting, the sign-ins (two-factor devices,
       recovery codes, API tokens), the full history, the deploy keys and
       the instance key. Protect it with a password: whoever reads it has
       those keys. If anything could not be read, the rest is written, what
       is missing is named, and the command fails.
       --structure-only writes the structure instead — the files a Source
       control commit holds, and no rows, accounts or uploads — for
       `feldspar sync deploy --from`.

  restore: restores everything in FILE — a backup from `feldspar backup`, from
       Settings → Backup, or from Saltcorn 1 — exactly as the Restore dialog
       does with nothing unticked. A restore adds and does not destroy: it
       drops no table, deletes no row and replaces no account, and each thing
       it left alone or could not restore is printed with why. It assembles what
       `serve` does to do it (modules are reinstalled, applications built), so
       give it the server flags the server is started with, or the same
       --environment. A server already running on the database loads the
       result when it is restarted. A password-protected backup is opened
       with --password P, or FELDSPAR_BACKUP_PASSWORD, or the password asked
       for at the terminal.

       restore --everything brings back the whole instance from a backup made
       with `backup --everything`: the same ids, sign-ins, history and
       instance key. Only into a new, empty instance with its own data
       directory; it is refused anywhere else. The old host's TLS settings,
       certificates and admin address are left out unless
       --with-host-settings says this host takes its place. It fails if
       anything in FILE was not restored. A backup from an older release is
       brought forward; one from a newer release is refused.

  registry: every configuration value of this installation, one JSON file
       at a time — what Source control → Registry edits. An ENTRY is its path
       (tables/tickets.json) or a kind and a name (table/tickets,
       setting/email, view/APP/NAME); `list` shows them, marking what is this
       instance's alone. `get` prints the JSON with secrets as the mask; `put`
       reads it from stdin, where the mask keeps the stored secret. A put or
       delete is planned and classified as a deploy is, and printed; it is
       applied only with --yes, which refuses a plan with blockers, and one
       that loses data unless --allow-destructive is given (a safety backup
       is written first).

  sync: source control for this installation's structure — what Source
       control does in the admin UI. `link` links it to a git repository's
       branch (the credential stored here is used, so generate a deploy key
       in the UI first for SSH), and `status` compares the base, the branch
       tip as of the last `pull`, and live, listing each entity by its KEY
       (table:tickets, view:APP/NAME). `commit` pushes every local change, or
       the KEYs given; a conflict is committed only with --keep-mine KEY.
       `deploy` applies the branch tip and `discard` returns KEYs to the
       base: each prints the plan and applies it only with --yes, which
       refuses a plan with blockers, and one that loses data unless
       --allow-destructive is given (a safety backup is written first).
       --full-backup also takes a full backup through every backup schedule
       first. Deploy is
       refused while there are local changes. `branch` lists the remote's
       branches, switches to NAME, or creates it from the tip with --create.
       `deploy --from FILE.zip` deploys a zip from `feldspar backup
       --structure-only` instead of the tip: on a linked installation in the
       tip's place, with the same rules; on one with no link additively — it
       creates and updates, and deletes nothing.

  app list: every application with its framework and the project directory
       its source is in on this machine; --json prints an array of
       {{id, name, subdomain, framework, file_store, source_dir, project_dir}}.

  app triggers: the triggers an application exposes, each as
       POST <api mount>/actions/<name> and api.run<Name>() in its generated
       client. add and remove change the list and rewrite the client; only a
       trigger with no event (when none) can be added. --json prints
       {{name, action, min_role, method, route, note}} per trigger. A server
       already running on the database serves the change when it is restarted;
       update_application over MCP changes a running one at once.

  server:"
    );
    let _ = writeln!(
        out,
        "    --bind ADDR  --static-dir DIR  --session-ttl-hours N  --secure-cookies"
    );
    let _ = writeln!(
        out,
        "    --https-port N           the port HTTPS is served on when TLS is on (default 443)"
    );
    let _ = writeln!(
        out,
        "    --public-https-port N    the port browsers reach HTTPS on, when a port forward
                             makes it differ from --https-port; public links carry it"
    );
    let _ =
        writeln!(out,
        "    --insecure-tls-host H    outbound HTTPS to H skips the certificate check (repeatable):
                             a host, *.domain, an address or a network such as 10.0.0.0/8"
    );
    let _ = writeln!(
        out,
        "    --base-domain DOMAIN     apps are served at <subdomain>.<domain>"
    );
    let _ = writeln!(
        out,
        "    --browser PATH           the headless Chromium view_app drives (default: chromium,
                             chromium-browser or google-chrome on PATH, not a snap)
    --no-browser-sandbox     start that browser with --no-sandbox
    --browser-contexts N     view_app runs that may hold a browser context at once (default 6)
    --pdf-renders N          PDFs `pdf.render` may render at once; a render beyond waits (default 2)
    --language-server PATH   the typescript-language-server the IDE runs (default: the one
                             this release ships, else on PATH)
    --claude-cli PATH        the Claude Code the IDE's terminal runs (default: claude on PATH)
    --preview-idle-minutes N unmount a run's preview after N idle minutes (default 60)"
    );
    let _ = writeln!(
        out,
        "    --max-request-body N     the largest request body read into memory, in bytes or
                             with K/M/G (default 2M); bigger bodies are a 413
    --max-upload-bytes N     the largest file one upload may be: the file manager, a
                             backup, an application's upload slots (default 256M)
    --code-max-file-bytes N  the most one code-body file read or write may carry
                             (default 8M); larger files are read in pieces
    --code-max-copy-bytes N  the most one host-side copy or concat in a code body
                             may move (default 256M)
    --trusted-proxies LIST   proxies (addresses or CIDR blocks, comma-separated) whose
                             X-Forwarded-For names the client, for per-IP rate limits
    --proxy-protocol MODE    off (default), required or optional: connections from a
                             trusted proxy begin with a PROXY v1/v2 header naming the
                             client (TLS passthrough); needs --trusted-proxies
    --access-log             write every finished request as a `request` security event
                             (one JSON line on stderr), whatever the log verbosity
    --runner SOCKET          start terminals, the coding agent's commands and unsafe
                             modules' scripts through `feldspar runner` on SOCKET
                             (default in-process)"
    );
    let _ = writeln!(
        out,
        "    --file-store NAME=PATH   connect a local directory as a named file store (repeatable)"
    );
    let _ = writeln!(
        out,
        "    --code-workers N         V8 isolates serving run_js_code bodies (default 2)
    --code-max-inflight N    runs each of those isolates keeps resident (default 256)
    --modules-dir PATH       where modules are installed (default: the platform's
                             data directory, e.g. ~/.local/share/feldspar/modules)"
    );
    let _ = writeln!(
        out,
        "    --python auto|off        whether this process starts its Python interpreter
                             (default auto: started by the first Python body, and
                             never in a binary built without the `python` feature)
    --python-max-inflight N  Python runs resident at once (default 32)
    --python-max-stuck N     runs that never returned before Python is refused
                             until a restart (default 8)
    --python-dir PATH        the virtual environment Python modules install into
                             (default: the platform's data directory, e.g.
                             ~/.local/share/feldspar/python)
    --python-bin PATH        the interpreter pip runs under (default: the release's
                             bundled python/bin/python3 beside bin/feldspar, else
                             python3 on PATH). It must be the same major.minor
                             version as the one this server was built against, or
                             the environment is refused rather than segfaulted on"
    );
    let _ = writeln!(
        out,
        "    --model-max-rows N       rows one model dataset may select (default 200000)
    --cmdstan DIR            the CmdStan Stan models use (default: $CMDSTAN, else
                             the newest ~/.cmdstan/cmdstan-*)
    --stan-cache-dir DIR     where compiled Stan programs are kept (default: the
                             platform's data directory, e.g.
                             ~/.local/share/feldspar/stan-cache)
    --stan-max-processes N   Stan chain processes at once, across every fit
                             (default: half the CPUs, at least 1)
    --stan-max-data-values N numbers one fit's bound data may hold (default 20000000)
    --stan-max-draws-bytes N bytes of draws one fit may store (default 1000000000)
    --stan-max-draws-response N
                             numbers one draws response may carry (default 2000000)
    --stan-summary-max-elements N
                             a generated quantity larger than this is summarised
                             on demand rather than at fit time (default 1000)"
    );
    out.push('\n');
    let _ = writeln!(out,
        "  a feldspar.toml environment may also carry `base_domain`, `bind`,
  `secure_cookies`, `https_port`, `public_https_port`, `insecure_tls_hosts`, `browser`, `browser_sandbox`, `pdf_renders`, `access_log`, `trusted_proxies`, `proxy_protocol`, `runner`, `max_upload_bytes`, `cmdstan` and the `stan_*` keys, so `serve --environment NAME` needs none of those flags —
  and so a build from the command line writes the same application URL into the
  generated documentation that the server would."
    );
    out.push('\n');
    let _ = writeln!(
        out,
        "  it may also pin the TLS settings — `ssl_mode`, `acme_contact_email`,
  `acme_directory_url`, `redirect_http_to_https` and `ssl_extra_domains` (a list). A key
  given there wins over the stored setting: Settings → SSL / TLS shows it read-only, and
  neither a restore nor Clear all can change it."
    );
    out
}

/// The blocks of `text` (see the module docs), each with its blank lines
/// dropped from the end.
fn blocks(text: &str) -> Vec<String> {
    let mut blocks: Vec<String> = Vec::new();
    for line in text.lines() {
        let starts = line.starts_with("  ") && !line[2..].starts_with(' ');
        if starts {
            blocks.push(line.to_owned());
        } else if let Some(block) = blocks.last_mut() {
            block.push('\n');
            block.push_str(line);
        }
    }
    blocks
        .into_iter()
        .map(|block| block.trim_end().to_owned())
        .collect()
}

/// Whether `block` explains `command`: `auth token: …`, `get-cfg / set-cfg: …`.
fn explains(block: &str, command: &str) -> bool {
    let Some((heading, _)) = block.split_once(':') else {
        return false;
    };
    !heading.contains('\n')
        && heading
            .split('/')
            .any(|name| name.split_whitespace().next() == Some(command))
}

/// The help of one command: its usage lines, what they mean, and the database
/// and server flags where it takes them. `None` for a name that is no command.
pub(crate) fn command_help(command: &str) -> Option<String> {
    // The one alias.
    let command = if command == "stan" {
        "cmdstan"
    } else {
        command
    };
    let text = usage();
    let blocks = blocks(&text);
    let prefix = format!("feldspar {command}");
    let lines: Vec<&String> = blocks
        .iter()
        .filter(|block| {
            block
                .trim_start()
                .strip_prefix(&prefix)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\n']))
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    let takes = |flags: &str| lines.iter().any(|line| line.contains(flags));
    let mut out = String::from("usage:\n");
    for line in &lines {
        let _ = writeln!(out, "{line}");
    }
    let mut section = |wanted: &dyn Fn(&str) -> bool| {
        for block in blocks.iter().filter(|block| wanted(block)) {
            let _ = write!(out, "\n{block}\n");
        }
    };
    section(&|block| explains(block, command));
    if takes("[database flags]") {
        section(&|block| {
            block.starts_with("  database (") || block.starts_with("  configuration file (")
        });
    }
    if takes("[server flags]") {
        section(&|block| block.starts_with("  server:"));
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Every command `main` dispatches has help: its name is read out of the
    /// dispatch itself, so a command added there cannot be forgotten here.
    #[test]
    fn every_command_has_help() {
        let main = include_str!("main.rs");
        let dispatch = &main[main.find("async fn run(").unwrap()..];
        let commands: Vec<&str> = dispatch
            .lines()
            .filter_map(|line| line.trim().strip_prefix("Some(\""))
            .filter_map(|rest| rest.split('"').next())
            .filter(|name| !name.starts_with('-'))
            .collect();
        assert!(commands.contains(&"serve") && commands.contains(&"auth"));
        for command in commands {
            assert!(command_help(command).is_some(), "no help for `{command}`");
        }
        assert!(command_help("nonsense").is_none());
    }

    #[test]
    fn a_command_s_help_is_its_own_and_names_the_flags_it_takes() {
        let help = command_help("auth").unwrap();
        for said in [
            "feldspar auth token --app",
            "--database-url URL",
            "--environment NAME",
            "DATABASE_URL",
            "auth token: starts a session",
        ] {
            assert!(help.contains(said), "{said}: {help}");
        }
        assert!(!help.contains("feldspar serve [database"), "{help}");
        assert!(!help.contains("--https-port"), "{help}");
        // `app` is not `api`, `api-token` or `build-app`.
        assert!(!command_help("app").unwrap().contains("feldspar api"));
        assert!(command_help("serve").unwrap().contains("--https-port"));
        assert!(
            command_help("set-cfg")
                .unwrap()
                .contains("get-cfg / set-cfg:")
        );
    }
}
