#!/bin/sh
# Elke knop uitproberen tegen de PRODUCTIEBOUW, met een Origin-kop.
#
# Dat allebei is het punt. De CSRF-controle van SvelteKit staat uit in ontwikkelmodus
# (`if (!__SVELTEKIT_DEV__)` in runtime/server/respond.js), en zonder Origin-kop lijkt een
# POST van curl nergens op wat een browser doet. Een test die dat allebei negeert gaf hier
# vier groene vinkjes voor knoppen die in productie allemaal 403 kregen.
#
#   npm run smoke
#
# Draait op een eigen wegwerpdatabase; de echte gegevens blijven onaangeraakt.

set -eu

PORT="${SMOKE_PORT:-5199}"
ORIGIN="http://localhost:$PORT"
WORK="$(mktemp -d)"
DB="$WORK/kaartenjager.db"
SERVER_PID=""
WEBHOOK_PID=""
FAILURES=0

cleanup() {
  [ -n "$SERVER_PID" ] && kill "$SERVER_PID" 2>/dev/null || true
  [ -n "$WEBHOOK_PID" ] && kill "$WEBHOOK_PID" 2>/dev/null || true
  rm -rf "$WORK"
}
trap cleanup EXIT INT TERM

say() { printf '%s\n' "$*"; }
fout() { printf 'FOUT  %s\n' "$*"; FAILURES=$((FAILURES + 1)); }

# ------------------------------------------------------------------ database

# Het schema hoort bij het programma, dus dat maakt hem aan — precies zoals in productie.
BIN="${KAARTENJAGER_BIN:-$HOME/.local/bin/kaartenjager}"
[ -x "$BIN" ] || BIN="../target/release/kaartenjager"
[ -x "$BIN" ] || { say "Geen kaartenjager-programma gevonden; bouw het eerst met cargo build --release."; exit 1; }

cat > "$WORK/kaartenjager.toml" <<'TOML'
card_search_terms = ["rtx 3090"]
part_search_terms = []

[[card]]
name = "RTX 3090"
patterns = ["3090"]
vram_gb = 24
used_price_low = 750
used_price_high = 925
alert_below = 700
suspicious_below = 450
TOML

# `check` maakt de database aan en zaait de zoektermen, net als bij de eerste start.
KAARTENJAGER_DB="$DB" KAARTENJAGER_CONFIG="$WORK/kaartenjager.toml" "$BIN" check > /dev/null

# Eén advertentie met een vondst erbij, zodat de knoppen iets hebben om op te werken.
sqlite3 "$DB" <<'SQL'
INSERT INTO listing (key, source, listing_id, title, url, first_seen, last_seen)
  VALUES ('vinted:1', 'vinted', '1', 'RTX 3090 test', 'https://example.invalid/1', 1000, 1000);
INSERT INTO sighting (key, seen_at, price_cents, asking_cents, favourite_count)
  VALUES ('vinted:1', 1000, 60000, 60000, 3);
INSERT INTO finding (key, matched_as, kind, confidence, reasons, warnings,
                     became_a_find_at, judged_at, product, level)
  VALUES ('vinted:1', 'RTX 3090', 'card', 'clear', '[]', '[]', 1000, 1000, 'videokaarten', 'top');
INSERT INTO decision (key, state, changed_at) VALUES ('vinted:1', 'inbox', 1000);
SQL

# -------------------------------------------------------------------- server

# De knop "nu zoeken" start een los proces. Alleen `run` wordt hier nagebootst, want deze
# proef gaat over de app en niet over de zoekmachine — het echte programma heeft zijn eigen
# zelftest. De stub doet er even over, zodat ook te zien is dat er niet twee rondes tegelijk
# starten.
#
# Al het andere gaat door naar het echte programma. Het instellingenscherm laat `check` en
# `config path` erdoor draaien, en juist dát is wat het scherm veilig maakt: een nagebootste
# controle die alles goedkeurt zou de proef groen maken voor een scherm dat in productie
# kapotte configuratie wegschrijft.
cat > "$WORK/nep-kaartenjager" <<STUB
#!/bin/sh
case "\$1" in
  run) sleep 2; printf '%s\\n' 'Eén advertentie wacht op beoordeling.' ;;
  *) exec "$BIN" "\$@" ;;
esac
STUB
chmod +x "$WORK/nep-kaartenjager"

node --input-type=module - "$WORK" <<'WEBHOOK' &
import { createServer } from 'node:http';
import { appendFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const directory = process.argv[2];
const receiver = createServer((request, response) => {
  if (request.method === 'POST') appendFileSync(join(directory, 'webhook-calls'), 'POST\n');
  request.resume();
  response.writeHead(204).end();
});
receiver.listen(0, '127.0.0.1', () =>
  writeFileSync(join(directory, 'webhook-port'), String(receiver.address().port))
);
WEBHOOK
WEBHOOK_PID=$!
for poging in $(seq 1 50); do
  [ -s "$WORK/webhook-port" ] && break
  sleep 0.1
done
[ -s "$WORK/webhook-port" ] || { say "De testwebhook kwam niet op."; exit 1; }
WEBHOOK_URL="http://127.0.0.1:$(cat "$WORK/webhook-port")"

say "==> Productiebouw starten op poort $PORT"
KAARTENJAGER_DB="$DB" PORT="$PORT" KAARTENJAGER_BIN="$WORK/nep-kaartenjager" \
  KAARTENJAGER_CONFIG="$WORK/kaartenjager.toml" KAARTENJAGER_DISCORD_WEBHOOK="$WEBHOOK_URL" \
  node build > "$WORK/server.log" 2>&1 &
SERVER_PID=$!

WACHT=0
until curl -sf "http://localhost:$PORT/" -o /dev/null 2>/dev/null; do
  WACHT=$((WACHT + 1))
  [ "$WACHT" -gt 100 ] && { say "De server kwam niet op:"; cat "$WORK/server.log"; exit 1; }
  sleep 0.1
done

# ------------------------------------------------------------------- acties

# $1 pad, $2 actie, $3 verwachte status, rest: formuliervelden
probeer() {
  pad="$1"; actie="$2"; verwacht="$3"; shift 3
  status=$(curl -sS -o "$WORK/antwoord.html" -w '%{http_code}' -X POST \
    -H "Origin: $ORIGIN" "$@" "http://localhost:$PORT$pad?/$actie")
  if [ "$status" = "$verwacht" ]; then
    say "ok    $actie ($status)"
  else
    fout "$actie gaf $status, verwacht $verwacht"
  fi
}

# Een geweigerde actie geeft bij een gewone formulierpost gewoon 200 met de melding in de
# pagina; de status uit fail() geldt alleen voor de fetch die use:enhance doet. Dus toetsen
# we op wat de gebruiker te zien krijgt.
zegt() {
  wat="$1"
  if grep -qF "$wat" "$WORK/antwoord.html"; then
    say "ok    de app zegt \"$wat\""
  else
    fout "de app zei niet \"$wat\""
  fi
}

say "==> De knoppen"
probeer "/" volgen 200 --data-urlencode 'key=vinted:1'
[ "$(sqlite3 "$DB" "SELECT state FROM decision WHERE key='vinted:1';")" = "watching" ] \
  || fout "volgen zette de staat niet op watching"

probeer "/" archiveren 200 --data-urlencode 'key=vinted:1'
[ "$(sqlite3 "$DB" "SELECT state FROM decision WHERE key='vinted:1';")" = "archived" ] \
  || fout "archiveren zette de staat niet op archived"
[ -n "$(sqlite3 "$DB" "SELECT price_when_archived FROM decision WHERE key='vinted:1';")" ] \
  || fout "archiveren onthield de prijs niet"

probeer "/archief" terug 200 --data-urlencode 'key=vinted:1'
[ "$(sqlite3 "$DB" "SELECT state FROM decision WHERE key='vinted:1';")" = "inbox" ] \
  || fout "terug zette de staat niet op inbox"

probeer "/" beoordelingKlaarzetten 200 --data-urlencode 'key=vinted:onbekend'
zegt "Deze advertentie is niet meer beschikbaar."
probeer "/" beoordelingKlaarzetten 200 --data-urlencode 'key=vinted:1'
zegt "De advertentie staat klaar voor handmatige beoordeling."
probeer "/" beoordelingKlaarzetten 200 --data-urlencode 'key=vinted:1'
zegt "Deze advertentie stond al klaar voor beoordeling."
curl -sS "http://localhost:$PORT/" -o "$WORK/antwoord.html"
zegt "Eén advertentie staat klaar voor beoordeling."
review_id=$(sqlite3 "$DB" "SELECT id FROM review_request WHERE key='vinted:1' AND answered_at IS NULL;")
if [ -n "$review_id" ]; then
  KAARTENJAGER_DB="$DB" KAARTENJAGER_CONFIG="$WORK/kaartenjager.toml" "$BIN" reviews take > "$WORK/wachtrij.json"
  printf 'Vraag om een foto van de staat.\n' \
    | KAARTENJAGER_DB="$DB" KAARTENJAGER_CONFIG="$WORK/kaartenjager.toml" \
      "$BIN" reviews answer "$review_id" --recommendation kijken > /dev/null
  curl -sS "http://localhost:$PORT/" -o "$WORK/antwoord.html"
  zegt "Beoordeling: kijken"
  zegt "Vraag om een foto van de staat."
  ! grep -Fq 'Eén advertentie staat klaar voor beoordeling.' "$WORK/antwoord.html" \
    || fout "een beantwoorde advertentie blijft in de wachtrij staan"
else
  fout "de beoordelingsknop zette geen verzoek in de wachtrij"
fi
[ "$(sqlite3 "$DB" "SELECT COUNT(*) FROM review_request;")" = "1" ] \
  || fout "een onbekende advertentie of tweede klik maakte een onjuiste reviewrij"
[ ! -s "$WORK/webhook-calls" ] || fout "het klaarzetten riep de Discord-webhook aan"

probeer "/" allesGezien 200 --data 'x=1'
[ -n "$(sqlite3 "$DB" "SELECT value FROM app_state WHERE name='last_visit';")" ] \
  || fout "alles gezien legde het bezoek niet vast"

say "==> De zoektermen"
probeer "/zoektermen" toevoegen 200 --data-urlencode 'term=rtx 4090 test' --data-urlencode 'product=videokaarten'
[ "$(sqlite3 "$DB" "SELECT product FROM search_term WHERE term='rtx 4090 test';")" = "videokaarten" ] \
  || fout "de zoekterm werd niet bij zijn product toegevoegd"
probeer "/zoektermen" toevoegen 200 --data-urlencode 'term=iets anders' --data-urlencode 'product=bestaat-niet'
zegt "Kies een product dat bestaat"
probeer "/zoektermen" toevoegen 200 --data-urlencode 'term=rtx 4090 test' --data-urlencode 'product=videokaarten'
zegt "staat er al"
[ "$(sqlite3 "$DB" "SELECT COUNT(*) FROM search_term WHERE term='rtx 4090 test';")" = "1" ] \
  || fout "een dubbele zoekterm kwam er toch bij"
probeer "/zoektermen" verwijderen 200 --data-urlencode 'term=rtx 4090 test'

say "==> De producten"
curl -sS "http://localhost:$PORT/" -o "$WORK/inbox.html"
grep -qF "topvondst" "$WORK/inbox.html" || fout "de inbox toont de topvondst niet als topvondst"
curl -sS "http://localhost:$PORT/producten" -o "$WORK/producten.html"
grep -qF "Videokaarten" "$WORK/producten.html" || fout "de productenpagina toont Videokaarten niet"
probeer "/producten" aanzetten 200 --data-urlencode 'id=videokaarten' --data-urlencode 'enabled=nee'
zegt "Videokaarten staat uit."
probeer "/producten" kleur 200 --data-urlencode 'id=videokaarten' --data-urlencode 'color=#a9d672'
[ "$(sqlite3 "$DB" "SELECT color FROM product WHERE id='videokaarten';")" = "#a9d672" ] \
  || fout "een gekozen kleur werd niet bewaard"
probeer "/producten" kleur 200 --data-urlencode 'id=videokaarten' --data-urlencode 'color=#000000'
zegt "Die kleur staat niet in het palet."
[ "$(sqlite3 "$DB" "SELECT color FROM product WHERE id='videokaarten';")" = "#a9d672" ] \
  || fout "een kleur buiten het palet overschreef de gekozen kleur"
[ "$(sqlite3 "$DB" "SELECT enabled FROM product WHERE id='videokaarten';")" = "0" ] \
  || fout "uitzetten zette het product niet uit"
curl -sS "http://localhost:$PORT/" -o "$WORK/inbox.html"
! grep -qF "RTX 3090 test" "$WORK/inbox.html" || fout "een uitgezet product staat nog in de inbox"
probeer "/producten" aanzetten 200 --data-urlencode 'id=videokaarten' --data-urlencode 'enabled=ja'
[ "$(sqlite3 "$DB" "SELECT enabled FROM product WHERE id='videokaarten';")" = "1" ] \
  || fout "aanzetten zette het product niet weer aan"
curl -sS "http://localhost:$PORT/?product=videokaarten" -o "$WORK/inbox.html"
grep -qF "RTX 3090 test" "$WORK/inbox.html" || fout "de inbox per product toont zijn vondst niet"

say "==> Zelf een ronde starten"
probeer "/" nuZoeken 200 --data 'x=1'
zegt "Ronde gestart"
# Twee rondes naast elkaar leveren niets extra's op en verdubbelen wel het aantal verzoeken
# aan Vinted en Marktplaats.
probeer "/" nuZoeken 200 --data 'x=1'
zegt "Er loopt al een ronde"

for poging in $(seq 1 50); do
  curl -sS "http://localhost:$PORT/" -o "$WORK/antwoord.html"
  grep -Fq "De ronde is klaar." "$WORK/antwoord.html" && break
  sleep 0.1
done
zegt "De ronde is klaar."
[ ! -s "$WORK/webhook-calls" ] || fout "de app stuurde ronde-uitvoer zelf naar Discord"

say "==> De instellingen"
curl -sS "http://localhost:$PORT/instellingen" -o "$WORK/instellingen.html"
grep -qF "$WORK/kaartenjager.toml" "$WORK/instellingen.html" \
  || fout "het instellingenscherm toont niet het bestand dat de wachter leest"
grep -qF "alert_below" "$WORK/instellingen.html" \
  || fout "het instellingenscherm toont de inhoud niet"

# Kapotte TOML mag nooit weggeschreven worden: dat is de enige reden dat dit scherm mag
# bestaan. Zonder deze controle is het een knop die de wachter vannacht stilzet.
VOOR="$(cat "$WORK/kaartenjager.toml")"
probeer "/instellingen" bewaren 200 --data-urlencode 'inhoud=dit is [geen geldige toml'
zegt "keurde dit af"
[ "$(cat "$WORK/kaartenjager.toml")" = "$VOOR" ] \
  || fout "kapotte TOML werd tóch weggeschreven"
[ ! -f "$WORK/kaartenjager.toml.nieuw" ] \
  || fout "de afgekeurde versie bleef als .nieuw achter"

# Ook een bestand dat wél geldige TOML is maar door `check` afgekeurd wordt — hier een
# kaartregel met een drempel boven het marktbereik — hoort te blijven liggen.
probeer "/instellingen" bewaren 200 --data-urlencode 'inhoud=card_search_terms = []
part_search_terms = []'
[ "$(cat "$WORK/kaartenjager.toml")" = "$VOOR" ] \
  || fout "een configuratie zonder zoektermen werd weggeschreven"

probeer "/instellingen" bewaren 200 --data-urlencode "inhoud=$VOOR
# door de proef toegevoegd"
grep -qF "door de proef toegevoegd" "$WORK/kaartenjager.toml" \
  || fout "een goedgekeurde wijziging werd niet weggeschreven"
[ -f "$WORK/kaartenjager.toml.vorige" ] \
  || fout "er werd geen vorige versie bewaard"
[ "$(cat "$WORK/kaartenjager.toml.vorige")" = "$VOOR" ] \
  || fout "de bewaarde vorige versie klopt niet"

say "==> De bescherming"
probeer_vreemd() {
  status=$(curl -sS -o /dev/null -w '%{http_code}' -X POST \
    -H 'Origin: https://evil.example' --data-urlencode 'key=vinted:1' \
    "http://localhost:$PORT/?/volgen")
  if [ "$status" = "403" ]; then
    say "ok    vreemde herkomst geweigerd (403)"
  else
    fout "een vreemde herkomst gaf $status, verwacht 403"
  fi
}
probeer_vreemd

status=$(curl -sS -o /dev/null -w '%{http_code}' -X POST \
  --data-urlencode 'key=vinted:1' "http://localhost:$PORT/?/volgen")
if [ "$status" = "403" ]; then
  say "ok    zonder Origin-kop geweigerd (403)"
else
  fout "zonder Origin-kop gaf $status, verwacht 403"
fi

say "==> De rondeduur"
rondeduur() {
  sqlite3 "$DB" "INSERT OR REPLACE INTO app_state (name, value) VALUES
    ('last_round_at', strftime('%s','now')), ('round_gap_seconds', '300'),
    ('last_round_problems', '[]'), ('last_round_seconds', '$1');"
  curl -sS -o "$WORK/antwoord.html" "http://localhost:$PORT/"
}
rondeduur 48
zegt "in 48 seconden"
grep -qF "De laatste ronde duurde" "$WORK/antwoord.html" \
  && fout "een ronde binnen het budget gaf toch een waarschuwing"
rondeduur 190
zegt "De laatste ronde duurde 3 minuten en 10 seconden."
zegt "2 minuten en 30 seconden"

say "==> Mini-pc's op score per euro"
sqlite3 "$DB" <<'SQL'
INSERT OR IGNORE INTO product (id, name, position, enabled) VALUES ('mini-pcs', 'Mini-pc''s', 9, 1);
INSERT INTO listing (key, source, listing_id, title, url, first_seen, last_seen) VALUES
  ('marktplaats:91', 'marktplaats', '91', 'ProDesk 400 G6 i5-10500T 16GB', 'https://example.invalid/91', 1000, 1000),
  ('marktplaats:92', 'marktplaats', '92', 'EliteDesk 805 G6 4650GE 16GB', 'https://example.invalid/92', 1000, 1000);
INSERT INTO sighting (key, seen_at, price_cents, asking_cents) VALUES
  ('marktplaats:91', 1000, 30000, 30000), ('marktplaats:92', 1000, 30000, 30000);
INSERT INTO finding (key, matched_as, kind, confidence, reasons, warnings, became_a_find_at,
                     judged_at, product, level, score_per_euro) VALUES
  ('marktplaats:91', 'Mini-pc, i5-10500T', 'computer', 'clear', '[]', '[]', 2000, 2000, 'mini-pcs', 'deal', 34.0),
  ('marktplaats:92', 'Mini-pc, Ryzen 5 PRO 4650GE', 'computer', 'clear', '[]', '[]', 1000, 1000, 'mini-pcs', 'top', 51.0);
SQL
curl -sS -o "$WORK/antwoord.html" "http://localhost:$PORT/?product=mini-pcs"
zegt "51 CPU Mark per euro"
eerste=$(grep -o "Mini-pc, [A-Za-z0-9 -]*" "$WORK/antwoord.html" | head -1)
[ "$eerste" = "Mini-pc, Ryzen 5 PRO 4650GE" ] \
  || fout "de hoogste score per euro hoort bovenaan te staan, bovenaan stond: $eerste"

say "==> Filteren, ultra en de eigen machine"
sqlite3 "$DB" <<'SQL'
INSERT INTO listing (key, source, listing_id, title, url, first_seen, last_seen) VALUES
  ('marktplaats:93', 'marktplaats', '93', 'M720q i5-9500T 32GB', 'https://example.invalid/93', 1000, 1000);
INSERT INTO sighting (key, seen_at, price_cents, asking_cents) VALUES ('marktplaats:93', 1000, 12000, 12000);
INSERT INTO finding (key, matched_as, kind, confidence, reasons, warnings, became_a_find_at,
                     judged_at, product, level, score_per_euro, memory_gb, cpu_mark) VALUES
  ('marktplaats:93', 'Mini-pc, i5-9500T', 'computer', 'clear', '[]', '[]', 3000, 3000, 'mini-pcs', 'ultra', 67.0, 32, 8012);
INSERT INTO app_state (name, value) VALUES ('reference_machine', '{"name":"ZenBook (i7-8565U)","cpuMark":5934}')
  ON CONFLICT(name) DO UPDATE SET value = excluded.value;
SQL
curl -sS -o "$WORK/antwoord.html" "http://localhost:$PORT/?product=mini-pcs"
zegt "ultra topvondst"
zegt "ZenBook (i7-8565U)"
zegt "CPU Mark 5.934"
zegt "CPU Mark 8.012"
curl -sS -o "$WORK/antwoord.html" "http://localhost:$PORT/?product=mini-pcs&geheugenVanaf=32"
zegt "Mini-pc, i5-9500T"
grep -q "Mini-pc, i5-10500T" "$WORK/antwoord.html" && fout "het geheugenfilter liet een vondst zonder 32 GB door"
curl -sS -o "$WORK/antwoord.html" "http://localhost:$PORT/?product=mini-pcs&prijsTot=200&scoreVanaf=40"
grep -q "Mini-pc, Ryzen 5 PRO 4650GE" "$WORK/antwoord.html" && fout "het prijsfilter liet een vondst van 300 euro door"
zegt "Mini-pc, i5-9500T"
curl -sS -o "$WORK/antwoord.html" "http://localhost:$PORT/?product=mini-pcs&cpuVanaf=8000"
zegt "Mini-pc, i5-9500T"
grep -q "Mini-pc, i5-10500T" "$WORK/antwoord.html" && fout "het CPU Mark-filter liet een vondst zonder bekende CPU Mark door"
curl -sS -o "$WORK/antwoord.html" "http://localhost:$PORT/?product=mini-pcs&cpuVanaf=9000"
grep -q "Mini-pc, i5-9500T" "$WORK/antwoord.html" && fout "het CPU Mark-filter liet een CPU Mark van 8.012 door bij 9.000"
curl -sS -o "$WORK/antwoord.html" "http://localhost:$PORT/?product=mini-pcs&trap=top"
zegt "Mini-pc, Ryzen 5 PRO 4650GE"
grep -q "Mini-pc, i5-10500T" "$WORK/antwoord.html" && fout "het trapfilter liet een goede deal door"

say "==> Bieden"
sqlite3 "$DB" <<'SQL'
INSERT OR IGNORE INTO product (id, name, position, enabled) VALUES ('beeldbuistelevisies', 'Beeldbuistelevisies', 10, 1);
INSERT INTO listing (key, source, listing_id, title, url, first_seen, last_seen, bidding) VALUES
  ('marktplaats:94', 'marktplaats', '94', 'Sony Trinitron', 'https://example.invalid/94', 1000, 1000, 1),
  ('marktplaats:95', 'marktplaats', '95', 'Philips crt', 'https://example.invalid/95', 1000, 1000, 1);
INSERT INTO sighting (key, seen_at, price_cents, asking_cents) VALUES
  ('marktplaats:94', 1000, 0, 0), ('marktplaats:95', 1000, 8000, 8000);
INSERT INTO finding (key, matched_as, kind, confidence, reasons, warnings, became_a_find_at,
                     judged_at, product, level) VALUES
  ('marktplaats:94', 'Beeldbuistelevisie', 'part', 'clear', '[]', '[]', 1000, 1000, 'beeldbuistelevisies', 'deal'),
  ('marktplaats:95', 'Beeldbuistelevisie', 'part', 'clear', '[]', '[]', 1000, 1000, 'beeldbuistelevisies', 'deal');
SQL
curl -sS -o "$WORK/antwoord.html" "http://localhost:$PORT/?product=beeldbuistelevisies"
# Intl zet een harde spatie tussen het euroteken en het bedrag.
grep -q "Bieden vanaf €[^0-9]\{1,2\}80" "$WORK/antwoord.html" || fout "een bod vanaf 80 euro staat er niet als Bieden vanaf € 80"
grep -q '>Bieden<' "$WORK/antwoord.html" || fout "een bod zonder minimum staat er niet als Bieden"
grep -q "€[^0-9]\{1,2\}0,00" "$WORK/antwoord.html" && fout "een bod staat er als €0,00"

# --------------------------------------------------------------------- slot

if [ "$FAILURES" -eq 0 ]; then
  say ""
  say "Alles goed."
else
  say ""
  say "$FAILURES controle(s) mislukt. Serverlog:"
  tail -20 "$WORK/server.log"
  exit 1
fi
