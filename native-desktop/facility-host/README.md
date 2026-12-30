# ShorelineOps facility host

This local review build serves a single facility on IPv4 loopback. SQLx bundles
SQLite. Use disposable synthetic data only. The database is the isolation
boundary for one tenant and one site. It must never be shared across facilities.
There is no hosted tenant router or LAN enrollment in this build.

## Access and session checks

The initial administrator provisions staff. Enter one exact wing label or enter
`*` explicitly to authorize the whole site. A blank assignment is refused.
The desktop starts with a blank field. When creating staff via the API, a
site-wide assignment requires both `unit_scope` set to `*` and
`confirm_site_wide` set to true. Older clients that supplied an automatic
asterisk must be upgraded. The host maps labels to persistent wing IDs. Only site-wide accounts can establish
new wings when authorized to create staff or residents. A wing grant cannot
authorize staff management, global audit access or changes to shared recipes.
Shared recipe reads remain available. The dietitian role is still required for
clinical verification and paper ticket review.

Resident reads and changes use the authenticated assignment. Lists omit
out-of-scope rows. Direct requests outside a wing return 403. A scoped packet
contains active residents in the assigned wing only. Staff can access it only
when every ticket's original and current wing match their assignment. This
includes printing, paper returns, reviews and kitchen totals. Mixed packets
and tickets without a recorded original wing require site-wide access.

The host validates each session and its site and tenant inside the operation's
transaction. Sign-out revokes one session. A site-wide administrator can
deactivate another staff account with `POST /api/v1/staff/{id}/deactivate`.
Deactivation, password changes and grant changes invalidate all existing
sessions for that account. A desktop clears cached work on the next signed-in
request returning 401. There is no remote screen lock for an idle desktop.

## Migration limits

Schema 6 upgrades versions 1 through 3 and 5 transactionally. The separate
v4 review schema is unsupported. All old sessions are revoked. Legacy
wildcard staff cannot sign in until reviewed, except the active initial
administrator identified by the successful setup audit event. If this
identity cannot be verified and no authorized administrator is available,
stop the migration pilot and follow the facility's recovery process.

A site administrator can find held accounts through `GET /api/v1/staff`
using `scope_review_required`. The desktop lists the hold. Review is API-only.
Use `POST /api/v1/staff/{id}/review-scope` for another active, held account.
The body must include a specific `unit_scope` (one wing or an explicitly
approved `*`) and a short `reason` without patient details. The server records
the decision and revokes old sessions. A review does not change a role,
reactivate an account, approve a diet or replace qualified human signoff.
Check exact wing mappings with the facility before any operational migration.
Legacy resident labels of `*` and blank labels stay unmapped. Legacy tickets
remain in history without inferring their print-time wing from today's census.
Do not use an operational database for acceptance testing.

From the repository root, with Rust 1.95 or later and the platform C build tools:

```powershell
cargo build --locked --manifest-path native-desktop/facility-host/Cargo.toml
cargo test --locked --manifest-path native-desktop/facility-host/Cargo.toml
$standaloneData = Join-Path ([IO.Path]::GetTempPath()) ("shoreline-host-" + [guid]::NewGuid())
cargo run --locked --manifest-path native-desktop/facility-host/Cargo.toml -- --data-dir $standaloneData
```

On Linux, run:

```sh
cargo build --locked --manifest-path native-desktop/facility-host/Cargo.toml
cargo test --locked --manifest-path native-desktop/facility-host/Cargo.toml
standalone_data=$(mktemp -d)
cargo run --locked --manifest-path native-desktop/facility-host/Cargo.toml -- --data-dir "$standalone_data"
```

In another terminal, run `curl.exe http://127.0.0.1:17365/api/v1/health` on
Windows or `curl http://127.0.0.1:17365/api/v1/health` on Linux. A healthy host
responds with HTTP 200 and `{"status":"ok","api_version":1}`. SQLite
unavailability after startup returns HTTP 503 without database details. Use
`--port` to select another port or pass `0` to request a free port. The host
prints the selected address once the database is ready.

Use a locally stored directory dedicated to this host. Stop it with Ctrl+C
and reuse the same directory when restarting. The host initializes
`facility.sqlite3` atomically and checks its application ID and schema version
on restart. Unrecognized database types and schema versions fail startup.

## Initialize a facility

Run the installed `shorelineops-facility-host` executable as the local operator
who owns the data directory. Use the same directory for initialization and
normal startup. For example, on Windows from the installation directory:

```powershell
$facilityData = Join-Path $env:LOCALAPPDATA 'ShorelineOpsNative/facility'
.\shorelineops-facility-host.exe --data-dir $facilityData --initialize-facility 'Example Facility'
.\shorelineops-facility-host.exe --data-dir $facilityData
```

On Linux:

```sh
facility_data="${XDG_DATA_HOME:-$HOME/.local/share}/shorelineops-native/facility"
shorelineops-facility-host --data-dir "$facility_data" --initialize-facility 'Example Facility'
shorelineops-facility-host --data-dir "$facility_data"
```

Initialization records the facility name and UTC creation time. Subsequent
initialization attempts fail and preserve the original record. Keep a stopped-host
copy of the test data directory before trying a new build.

`GET /api/v1/setup` returns `{"facility_initialized":false}` on an empty host or
`{"facility_initialized":true}` after initialization. This endpoint reports the
presence of the facility record. Keep the data directory under OS access controls
and use synthetic data until identity, clinical workflows and recovery are ready.
The desktop supports initial administrator setup. Managed backup and restore
still require acceptance.
