# Installing k-vet

k-vet is deployed as a container image holding the backend binary and the built web interface,
against the PostgreSQL server the host already runs. The image is **built on the machine that
runs it** — nothing is pulled from a registry.

Instances are systemd units, `k-vet@prod` and `k-vet@staging`, so the same machine can run the
practice's own installation and a place to try a release first. Everything below is written for
one instance called `prod`; a second is the same steps with a different name, a different port
and a different database. If you only ever want one, use `prod` and ignore the rest.

This guide assumes a 64-bit Raspberry Pi OS or any Linux host with Docker Engine 23 or newer
(for BuildKit), systemd, and PostgreSQL 15 or newer:

```bash
docker --version && systemctl --version | head -1 && psql --version
```

## 1. Get the sources

```bash
git clone <this repository> k-vet && cd k-vet
```

Everything below runs from that directory. The files that matter for a deployment are
`Dockerfile`, `deploy/k-vet@.service`, `deploy/env.example` and `deploy/promote.sh`.

Keep the checkout somewhere stable — `deploy/promote.sh` builds from it, checking out the tag
it was asked for.

## 2. Prepare the host files

Three paths are mounted into the container, and they are the only state that lives outside the
database:

| Host path | Container path | Contents | Access needed |
| --- | --- | --- | --- |
| `/srv/k-vet/prod/config.toml` | `/etc/k-vet/config.toml` | operator configuration | read |
| `/srv/k-vet/prod/templates/` | `/etc/k-vet/templates` | invoice PDF and email templates | read + write |
| `/srv/k-vet/prod/attachments/` | `/var/lib/k-vet/attachments` | uploaded files, invoice PDFs, logo | read + write |

Put them on the USB SSD, not the SD card — the same rule as the database. `/srv/k-vet/<instance>`
is only the default: the instance's directory is `KVET_DATA_DIR` in its environment file
([section 5](#5-build-and-start)), so `/mnt/ssd/k-vet/prod` works just as well. The paths below
are the default.

**A second instance gets its own three, under `/srv/k-vet/staging/`, and the attachments
directory in particular must not be shared.** That is not tidiness: attachment storage is
content-addressed and deduplicated, and the nightly sweep decides what to delete by asking its
*own* database what is still referenced. Two instances over one directory would let the test one
quietly delete files the practice's invoices point at.

**The container runs as the image's `ubuntu` user — uid 1000 and gid 1000 — so all three paths
must be accessible to that uid and gid.** On Raspberry Pi OS the first login user is already
1000:1000, so a checkout made by that user needs nothing further. Otherwise:

```bash
sudo mkdir -p /srv/k-vet/prod/templates /srv/k-vet/prod/attachments
sudo cp config.example.toml /srv/k-vet/prod/config.toml
sudo chown -R 1000:1000 /srv/k-vet/prod
ls -n /srv/k-vet/prod    # owner and group of all three must read 1000 1000
```

Getting this wrong shows up as one of three things, all of them loud except the last:

- the container exits at startup saying it cannot read the configuration — permission denied,
  with the `chown` to run,
- it exits saying the attachments directory is not writable — uploads and invoice PDFs would
  otherwise fail at the first use, so this is checked before anything else starts,
- `templates/` stays empty and a warning says seeding was skipped. The container still starts:
  the email templates show as unavailable in the app (each naming its missing file), so invoices
  can be released but not emailed until the files are there; a `typst_template` pointing into
  that directory fails the PDF until its file is there, an empty one uses the compiled-in
  layout.

Adding `--user` to the unit's `docker run` works if 1000 is taken on your host, but then the same
ownership rule applies to whichever uid/gid you substitute.

## 3. Write the configuration

`config.example.toml` documents every option in German and English. Three values differ from a
bare-metal setup and must be right for the container:

```toml
[server]
listen_address = "0.0.0.0"          # inside the container; the unit publishes the host port

[database]
url = "postgres://kvet:PASSWORD@host.docker.internal:5432/kvet"   # the host's own server

[storage]
attachments_dir = "/var/lib/k-vet/attachments"  # the mount, not a host path
```

The remaining decisions:

| Section | Key | What to set |
| --- | --- | --- |
| `[server]` | `port`, `base_url` | Keep 8080 (the published port) and set `base_url` to the URL the vet types. An `https://` value also switches the session cookie to `Secure`. |
| | `web_dir` | Leave at `/usr/share/k-vet/web` — that is where the image puts the built interface. |
| | `log_level` | `info`; `debug` adds request and SQL detail. |
| `[auth]` | `username`, `password_hash` | The single login. Generate the hash after the first build: `docker run --rm -i k-vet:1.0.0 --hash-password` (type the password, it prints an argon2id hash). Never store the plain password. |
| `[database]` | `max_connections` | 5 is plenty for one user. |
| `[storage]` | `max_upload_mb` | The one limit on an upload (25 MB by default — a phone's photo is several); larger files are refused with 413 and the page says how large a file may be. A reverse proxy in front must allow at least as much (nginx: `client_max_body_size 25m;`, its default is 1 MB). |
| `[mail]` | `smtp_*`, `from_*` | The practice's own mail server; `smtp_tls` is `starttls`, `tls` or `none`. |
| `[invoice]` | `number_pattern` | e.g. `{year}-{counter:4}` → `2026-0042`. The counter's scope follows the date placeholders: with `{year}` it restarts yearly, with `{year}`+`{month}` monthly, without any date part it runs forever. It never decrements and a number is never reissued. |
| | `typst_template` | Empty uses the compiled-in PDF template. To edit it, point at `/etc/k-vet/templates/invoice.typ` — the entrypoint seeds it on first start. See [templates.md](templates.md). |
| | `[[invoice.email_templates]]` | The email templates to choose from, `name`, `file` and `subject` each, the first preselected; the file is the mail's text, the subject is set here. `file` is a name in `/etc/k-vet/templates`, where the entrypoint seeds `invoice-email.txt`; without the list that one is "Standard". A missing file is shown in the app, not a reason to stop. See [templates.md](templates.md). |
| `[travel_expenses]` | `rate_per_double_km`, `minimum` | GOT § 10 values: `3.50` per double kilometre, `13.00` minimum. Update when the fee schedule changes. |
| `[dav]` | `enabled`, `calendar_name`, `addressbook_name`, `duration_minutes`, `past_days`, `time_zone` | Optional. The appointments as a calendar and the customers as contacts on the vet's phone — see [The calendar and the contacts on the phone](#the-calendar-and-the-contacts-on-the-phone). Off unless `enabled = true`. |
| `[customers]` | `archive_after_death_days` | Optional. Customers whose animals have all died are archived at night this many days after the last death; the first run archives all older cases too. Left out or `0`, nobody is archived by itself. |
| `[maps]` | `api_key` | Optional. A Google Maps Platform key with the **Routes API** and the **Address Validation API** enabled, and restricted to those two. With it a new Wegegeld line fills in its kilometres (the last visit's, else Google's shortest route from the practice to the customer's home) and a customer's address is checked as it is typed. Empty, nothing is sent to Google and the kilometres are typed by hand; the "In Google Maps öffnen" links work either way. |

**What Google receives**, with a key: the practice address and a customer's home address for a
route, a typed customer address for the check — street, postcode, town and country, never a name.
Nothing Google answers is stored except the kilometres the vet keeps on the line. The container
needs outgoing HTTPS to `routes.googleapis.com` and `addressvalidation.googleapis.com` for this;
without it the lines simply stay without kilometres and say why. At a single practice's volume
both APIs stay inside Google's free monthly allowance.

The database password lives here and nowhere else — it is the role's password from
[section 4](#4-the-database), and this file is the only copy. `chmod 600` it; the container
reads it as uid 1000.

The instance's **time zone** is not in this file but in `/etc/k-vet/<instance>.env`, and it
defaults to `Europe/Berlin`. It is not cosmetic: the application asks the system what day it is
for the **invoice date**, an intake's arrival date, today's Termine and the nightly job, so a
container left on UTC dates an invoice written after midnight to the previous day — and, if
`invoice.number_pattern` carries date parts, to that day's counter. Set `KVET_TZ=` there for a
practice somewhere else.

A staging instance also sets `environment_label` (a banner, so it cannot be mistaken for the
practice's own) and `session_cookie = "kvet.sid.staging"`, and should point `[mail] smtp_host` at
something dead — its invoice mails then collect on its dashboard as failed, which is harmless
there. The cookie name matters because browsers keep cookies per host, not per port: with
both instances answering on the Pi's address and the same name, signing in to one signs the other
out.

Practice name, address, e-mail, bank details (IBAN, BIC, bank name), VAT ID, logo and the global
CC/BCC addresses are **not** in this file — the vet edits them in the application under
*Einstellungen*.

## 4. The database

k-vet uses the PostgreSQL server the host already runs; it does not bring one. Put its data
directory on the **USB SSD, never the SD card** — write-ahead logging destroys SD cards.

### The role and the database

Create a login role and a database it owns. Ownership is the simplest way to give the application
the rights it needs; the alternative is two explicit grants, below.

```sql
CREATE ROLE kvet LOGIN PASSWORD 'the-password-from-your-config';
CREATE DATABASE kvet OWNER kvet ENCODING 'UTF8';
```

**One role per instance, each owning its own database**, so a mistake in one instance's
`config.toml` cannot open the other's data:

```sql
CREATE ROLE kvet_staging LOGIN PASSWORD 'the-password-from-the-staging-config';
CREATE DATABASE kvet_staging OWNER kvet_staging ENCODING 'UTF8';
```

Invoice numbers are allocated per database and never reused, so two instances must never share
one — quite apart from the test one then billing against the practice's counter.

### Letting the container in

The application runs in a container and PostgreSQL does not, so the connection arrives over the
Docker bridge — which a default installation does not accept. Two edits, then a reload:

```conf
# postgresql.conf — confirm the address with `ip addr show docker0`
listen_addresses = 'localhost,172.17.0.1'
```

```conf
# pg_hba.conf — role and database names match, so neither instance can reach the other's
host  kvet          kvet          172.16.0.0/12  scram-sha-256
host  kvet_staging  kvet_staging  172.16.0.0/12  scram-sha-256
```

```bash
sudo systemctl reload postgresql
```

Keep 5432 off the network itself; `listen_addresses` above is the loopback and the bridge, not
`*`.

**The encoding must be UTF-8.** Every practice name, patient name and clinical note is German text,
and the invoice PDF is rendered from what the database returns.

That is the whole setup. Do **not** grant `SUPERUSER`, `CREATEDB` or `CREATEROLE` — none is
required, as the section below explains.

### If the role cannot own the database

Where the database already exists and belongs to someone else, two grants are enough:

```sql
GRANT CREATE ON DATABASE kvet TO kvet;   -- for CREATE EXTENSION and CREATE SCHEMA
\connect kvet
GRANT ALL ON SCHEMA public TO kvet;      -- for the tables, types, functions and triggers
```

The second one is easy to miss. Since **PostgreSQL 15** the `public` schema is no longer writable
by everyone, so a role with only `CONNECT` fails on the very first migration with
`permission denied for schema public` — even though it can log in perfectly well.

### What the migrations create, and why those rights

| The migrations run | Needs | Where |
| --- | --- | --- |
| `CREATE EXTENSION IF NOT EXISTS pg_trgm` | `CREATE` on the **database** | `0001` — trigram indexes behind customer, patient and drug search |
| `CREATE SCHEMA IF NOT EXISTS tower_sessions` | `CREATE` on the **database** | `0007` — the login session store |
| tables, enum types, functions, triggers, indexes | `CREATE` on schema **public** | all migrations |

`pg_trgm` is a *trusted* extension from PostgreSQL 13 onwards, which is why installing it needs no
superuser — only `CREATE` on the database. On PostgreSQL 12 or older it would, but k-vet is
developed and tested against PostgreSQL 16.

### The connection URL

```toml
[database]
url = "postgres://kvet:PASSWORD@host.docker.internal:5432/kvet"
max_connections = 5
```

`host.docker.internal` is the host itself; the unit supplies it with
`--add-host=host.docker.internal:host-gateway`. A staging instance points at
`kvet_staging` with its own role and password.

**Percent-encode any special character in the password** — `@`, `/`, `:`, `?`, `#` and `%` all
mean something in a URL, so a password of `p@ss/wort` becomes `p%40ss%2Fwort`. A password that ends
up splitting the URL usually shows as a host-not-found or database-not-found error rather than an authentication one,
which sends you looking in the wrong place. Generating the password with `openssl rand -hex 16`, as
section 3 suggests, avoids the question entirely.

`max_connections = 5` is ample for a single user. It is a *pool* size: the server's own
`max_connections` must be at least this plus whatever else uses it.

### Migrations apply themselves

The application runs its migrations at every start, so there is no separate step and no `sqlx-cli`
on the server. A migration that fails aborts start-up rather than leaving the schema half-applied,
and the error names the migration.

This also means **the database must be reachable before the application starts**. The unit orders
itself after `postgresql.service`; against an external server, make sure it is up first.

### Checking it worked

```bash
psql "postgres://kvet:PASSWORD@localhost:5432/kvet" -c "\dt"        # 22 tables
psql "postgres://kvet:PASSWORD@localhost:5432/kvet" \
     -c "select count(*) from _sqlx_migrations;"                   # one row per migration
psql "postgres://kvet:PASSWORD@localhost:5432/kvet" \
     -c "select count(*) from service where type = 'got';"          # 1006 GOT positions
```

The GOT fee schedule is imported by migrations, so a fresh database already has all 1006 positions.

### Starting over

The application cannot drop its own schema, deliberately — emptying a database is the database's
job, and a flag inside the application knows only *that* a reset was allowed, never *which*
database it was aimed at. Stop the instance and use PostgreSQL:

```bash
sudo systemctl stop k-vet@staging
sudo -u postgres dropdb kvet_staging
sudo -u postgres createdb -O kvet_staging kvet_staging --encoding=UTF8
sudo systemctl start k-vet@staging          # migrations run at start, as always
```

The attachments directory is not touched by this, so clear it in the same breath if you want a
clean slate — otherwise its files stay while the rows that pointed at them are gone.

This is a commissioning and test-environment tool. **Check the database name twice**, and once the
practice has billed anything, restore from a backup instead — see [Backups](#backups).

## 5. Build and start

Install the unit and the environment file once:

```bash
sudo cp deploy/k-vet@.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo mkdir -p /etc/k-vet
sudo cp deploy/env.example /etc/k-vet/prod.env
sudoedit /etc/k-vet/prod.env          # KVET_VERSION, KVET_DATA_DIR, and the port if not prod
```

If `KVET_DATA_DIR` is on a disk mounted at boot — the USB SSD — tell systemd, so the instance
waits for the disk and is stopped before it goes away. A drop-in keeps this out of the unit file,
which you will copy over again on upgrades:

```bash
sudo systemctl edit k-vet@.service    # add the two lines below, save
```

```ini
[Unit]
RequiresMountsFor=/mnt/ssd
```

Without it, a disk that is late or missing at boot makes the instance fail to start with
`bind source path does not exist` — loud, but only after the fact. The unit uses `--mount`
rather than `-v` precisely so that it fails there, instead of starting on empty directories
Docker would create in the disk's place.

Build the image and start the instance:

```bash
git checkout v1.0.0                                          # a released tag
docker build --build-arg KVET_VERSION=1.0.0 -t k-vet:1.0.0 . # first build on a Pi: 30–60 min
sudo systemctl enable --now k-vet@prod
systemctl status k-vet@prod
curl -fsS localhost:8080/healthz                             # → ok
```

After the first time, `deploy/promote.sh prod 1.0.1` does all of that — see
[releasing.md](releasing.md).

The first build compiles the whole Rust dependency tree, Typst included; give the Pi swap
headroom (2 GB is comfortable) and let it run. Rebuilds reuse BuildKit's cargo and target caches
and take minutes. Schema migrations run automatically every time the container starts, so there
is no separate migration step.

Logs: `journalctl -u k-vet@prod -f`.

A second instance is the same three commands with `staging` in place of `prod`, a different
`KVET_HTTP_PORT`, its own `KVET_DATA_DIR`, and a `config.toml` there pointing at `kvet_staging`. Give it an
`environment_label` so it cannot be mistaken for the real one and its own `session_cookie` so the
two can be open side by side, and point its `[mail] smtp_host`
somewhere dead — an instance holding copied data and a working mail server will send real
invoices to real customers.

## 6. First login

Open `base_url` in a browser and sign in with the credentials from `[auth]`. Then, in this order:

1. **Einstellungen** — practice name, address (street, postcode, town, country), practice e-mail,
   IBAN, BIC, bank name, VAT ID, logo. These appear on every invoice
   generated afterwards, so fill them in before billing anything.
2. **Leistungen** — the GOT 2022 catalogue is already there (surgical positions hidden). Add the
   practice's own positions, including a travel-expenses position if house calls are billed.
3. **Apotheke** — suppliers, manufacturers, drugs with their packagings, then a stock intake per
   lot.

The interface is German by default; `de`/`en` in the corner switches languages, and numbers,
dates and money follow the chosen locale on input as well as on display.

### Plain HTTP on the LAN

Reached as `http://` on the Pi's address — the setup above — the application works, but the
browser does not consider the page a secure one, and says so in one place: Chrome flags
**downloads** as insecure, which here means the ZIP of invoices for bookkeeping (*Rechnungen →
Alle PDFs herunterladen*). The file is exactly what the server sent; choose **Keep** (*Behalten*).
Invoice PDFs are not affected — they open in the browser instead of downloading.

No setting in k-vet changes this; serving it over HTTPS does. k-vet has no TLS of its own, so
that means a reverse proxy in front with a certificate the devices trust, and
`base_url = "https://…"`, which also marks the login cookie `Secure`.

HTTPS is also what lets the browser open the camera: the camera button beside a scan field —
for the codes printed white on black, which a scanner does not find — shows a live picture only
on a secure page. Over plain HTTP it can still take a photo with the phone's camera app.

### The calendar and the contacts on the phone

With `[dav] enabled = true`, k-vet serves the appointments as a calendar over CalDAV and the
customers as an address book over CardDAV, both at `<base_url>/dav/`. The phone syncs them with
any CalDAV/CardDAV sync app, so the appointments appear in its calendar app and the customers in
its contacts; nothing goes to Google or anyone else.

- **Reaching it.** The phone has to reach the Pi: in the practice's network, and on the road
  through the practice's VPN (a router's own WireGuard is enough). If the phone cannot resolve
  the Pi's name over the VPN, use its address.
- **Signing in.** In the sync app, add an account "with URL and user name": the address from
  *Einstellungen → Kalender und Kontakte auf dem Handy*, the k-vet user name and the k-vet
  password. Choose the calendar (`calendar_name`) and the address book (`addressbook_name`). After the
  password is changed in `[auth]`, enter the new one in the app too. Plain HTTP works; the
  password then crosses the practice network unencrypted, as the browser login does (inside the
  VPN it is encrypted anyway). HTTPS via a reverse proxy closes that for both.
- **What the phone shows.** Each appointment from `past_days` back on, with the customer, the
  animals (name and species), the address to navigate to, the phone number, the note, the drugs
  to bring, and a link back to k-vet; `duration_minutes` long.
- **What the phone may change.** An entry made on the phone becomes an appointment; its customer
  is chosen in k-vet, where customers named in its title are suggested. Moving an entry moves its
  appointment, unless its invoice is already written. Deleting one deletes an empty appointment,
  and only hides one with something recorded on it — a customer or a note from k-vet is enough
  ("Wieder im Kalender zeigen" brings it back).
  The texts of k-vet's entries are generated and not read back. All-day and recurring entries
  cannot be appointments; they are kept as they are.
- **The contacts.** Every customer with a name, as "Erika Mustermann (Bello, Minka)" — what an
  incoming call shows — with the numbers, e-mail addresses, the address, and a note with the
  animals' species and a link back to k-vet. A contact made on the phone becomes a customer
  marked "Vom Handy" until it is completed in k-vet, and what it holds beyond k-vet's fields (a
  note, a third number) is kept in the Warnhinweis; an edit changes name, numbers, e-mail
  addresses and address. A contact deleted on the phone comes back at the next sync: archive the
  customer in k-vet instead — or, while it is still incomplete ("Vom Handy"), delete it there,
  and it disappears from the phone too.
- **Moving the customers off Google.** Once the address book has synced, delete the customers
  from the phone's Google contacts — otherwise each shows twice, and the Google copies stay with
  Google. Take the contacts permission away from messengers and other apps that upload the
  address book (Android: *Settings → Apps → … → Permissions → Contacts*).

### A barcode scanner for deliveries

"Lieferung einbuchen" (Apotheke) and every Wareneingang read a USB barcode scanner. k-vet needs no
driver and no setting for it: the scanner works as a keyboard, types what it reads, and presses
Enter. Set it up once, with its manual's configuration codes:

- **Keyboard mode** (USB HID), with **Enter** after each scan.
- **German keyboard layout** (Deutsch / QWERTZ). On the default US layout, Y and Z swap and
  symbols come out wrong, so batch numbers read wrong.
- **2D codes on.** The Data Matrix on a pack is what carries batch and expiry; a scanner for 1D
  codes only reads the EAN and the PZN.
- **The group separator (GS, FNC1) transmitted.** It ends the batch inside a GS1 Data Matrix;
  most scanners send it as Ctrl+], which k-vet takes. Some can also send the code "written out"
  (`(01)…(17)…(10)…`), which needs no separator.

To check the setup, scan a pack into "Code hinzufügen" on a drug's page. "Zuletzt gelesen" under
the field shows exactly what arrived, control characters as symbols (␝ for the group separator):
a Data Matrix should show `[)>␞06␝9N11…␝1T…` (IFA format) or `0104150…17…10…␝21…` (GS1).

The codes are attached to a drug once, on its page or right from the delivery when a pack is not
known yet; only the product code is kept (EAN, or the PZN), not the batch or expiry.

## Monitoring

- `GET /healthz` — "ok" only while k-vet runs and its database answers (503 otherwise); no
  session required. Also the image's `HEALTHCHECK`.
- `GET /metrics` — Prometheus text format: request counts and latency histograms labelled by
  route pattern. Unauthenticated, so keep the published port off the open internet or restrict
  `/metrics` in a reverse proxy.

### An alarm when k-vet is not up

A Pi that reboots on its own can come back without k-vet — a unit that is not enabled, a start
that failed. `k-vet-health@.timer` notices: every five minutes (the first time five minutes after
boot) it asks the instance's `/healthz` and pings an outside service such as healthchecks.io —
its ping URL when the answer is "ok", the URL's `/fail` with what went wrong otherwise. Since the
alarm comes from outside, it also goes off when the pings stop altogether: the Pi is down, or the
timer itself is not running.

1. At healthchecks.io, create a check with the period **5 minutes** and the grace time
   **10 minutes**, and copy its ping URL.
2. Put it into the instance's env file: `KVET_HEALTHCHECK_URL=https://hc-ping.com/…` in
   `/etc/k-vet/prod.env`.
3. Install and start the timer:

   ```bash
   sudo cp deploy/k-vet-health@.service deploy/k-vet-health@.timer /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable --now k-vet-health@prod.timer
   sudo systemctl start k-vet-health@prod.service   # one check now; the check shows a ping
   systemctl list-timers 'k-vet-health@*'
   ```

`systemctl status k-vet-health@prod.service` shows the last check; a failed one says why (for
example `curl: (7) Failed to connect` when k-vet is not running, `503` when its database does not
answer). A staging instance needs no alarm; leave its `KVET_HEALTHCHECK_URL` empty.

Nightly at 03:00 the service refreshes the picker's usage weights and deletes abandoned drafts
(opened, never filled in, older than a day). An appointment without a date stays as soon as
anything was written on it — a note, a customer, something to bring: it is a to-do. On the first of each month it also removes uploaded
files nothing references any more, and stored files the database does not know — never while the
database knows none at all, which is a new or wrong database rather than an empty practice.

## Backups

**Back up the database dump and the attachments directory together, from the same point in
time.** Either one alone is incomplete: the database holds the metadata and every invoice's
content, the directory holds the bytes of the PDFs and patient files they point at. The mounted
`config.toml` and `templates/` are worth keeping too — they are small and hold your setup.

The practice's Pi does this with its borgmatic: the `postgresql_databases:` hook dumps `kvet`
(`format: custom`, so a restore can be selective) into the same archive as the instance's
`KVET_DATA_DIR`, off the Pi, and borgmatic's `healthchecks:` reports a night without a backup. A new
instance or a moved `KVET_DATA_DIR` has to be added there; k-vet itself backs up nothing.

By hand, before something risky:

```bash
sudo -u postgres pg_dump --format=custom kvet > kvet-$(date +%F).dump
sudo tar -czf kvet-files-$(date +%F).tar.gz -C /srv/k-vet/prod attachments templates config.toml  # KVET_DATA_DIR
```

Restoring: stop the instance, restore the dump into a **new, empty** database as
[releasing.md](releasing.md#rolling-back) shows, unpack the files into its `KVET_DATA_DIR`, then
start it again. Verify a restore before you need it — open an old invoice's PDF and check a
patient file opens.

Whether every file the database names is really there, for a restore or the running instance (it
prints the missing ones, and nothing when all is well):

```bash
sudo -u postgres psql -d kvet -At -c 'SELECT DISTINCT sha256 FROM attachment' |
  while read -r sha; do
    sudo test -f "/srv/k-vet/prod/attachments/${sha:0:2}/${sha:2:2}/$sha" || echo "missing: $sha"
  done
```

### Restoring into another instance

A dump remembers who owned every table, and `pg_restore` puts that owner back. Restored into the
database it came from, that is exactly right. Restored anywhere else — production data into
staging, a dump from a development machine — the tables end up owned by the *source* role (or by
`postgres`, if that role does not exist here), and the instance fails on its first start with:

```text
applying migrations: … permission denied for table _sqlx_migrations
```

If the source role *does* exist here, it is worse than an error: staging's tables now belong to
production's role. Restore into a fresh database and let the target role create everything:

```bash
sudo systemctl stop k-vet@staging
sudo -u postgres dropdb kvet_staging
sudo -u postgres createdb -O kvet_staging -E UTF8 kvet_staging
sudo -u postgres pg_restore -d kvet_staging --no-owner --no-acl --role=kvet_staging kvet-….dump
sudo systemctl start k-vet@staging          # migrations newer than the dump run now
```

`--no-owner` skips the dump's `ALTER … OWNER TO`, `--role` runs the restore as the instance's
role so it owns what it creates, and `--no-acl` leaves the source machine's grants behind. To check
an existing database, every row here should name the instance's role:

```bash
sudo -u postgres psql -d kvet_staging -c "
  SELECT n.nspname, pg_get_userbyid(c.relowner) AS owner, count(*)
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
  WHERE n.nspname IN ('public', 'tower_sessions') GROUP BY 1, 2 ORDER BY 1, 2;"
```

Back up the practice's instance. A test instance holds nothing worth keeping, and including it
would double the archive for data you are happy to drop.

## Upgrading

Upgrades go through a release, so this has its own guide: **[releasing.md](releasing.md)**. The
short version, on the Pi:

```bash
deploy/promote.sh staging 1.2.3     # try it here first
deploy/promote.sh prod    1.2.3     # then the identical image
```

Migrations run at start and are forward-only, so an older image will not run against a newer
schema. `promote.sh` dumps the production database before touching it, because that dump — not
the previous image — is what a rollback actually needs. Watch `journalctl -u k-vet@prod -f` on
the first start after an upgrade.

`docker image prune` cleans up untagged layers; leave the tags production is on and the one
before it, or there is nothing to go back to.

## Running without Docker

Not supported as a deployment. The binary alone works for development —
`cargo run` in `k-vet-backend/` with `npm run dev` in `k-vet-web/` — but a production install
needs the built interface on disk and the paths above, which is exactly what the image provides.

A development setup still needs a database, and the rules are the same as in
[section 4](#4-the-database): a role that owns a UTF-8 database, no superuser. The quickest one is
`docker compose -f docker-compose.dev.yml up -d db` from the repository root — the file is for
development only and is not used for deployment — which gives
`postgres://kvet:kvet@localhost:5432/kvet`. Without `db` it also builds the image and runs it
against that database on `http://localhost:8080`; the file's header says which two lines of
`config.toml` that needs.
