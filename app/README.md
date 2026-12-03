# De werkbank

De app naast de wachter. Het Rust-programma zoekt en schrijft; hier kijk je, leg je weg, volg je en zet je advertenties klaar voor handmatige beoordeling.

SvelteKit met server-routes. De database wordt gelezen met **`node:sqlite`**, dat sinds Node 22
in Node zelf zit — dus geen `better-sqlite3`, geen native module, geen compiler op de server.

## Draaien

```sh
npm install
KAARTENJAGER_DB=~/.local/share/kaartenjager/kaartenjager.db npm run dev
```

De database moet al bestaan: draai eerst één keer `kaartenjager run`. De app maakt hem
bewust niet aan — het schema hoort bij het programma, en een app die zelf tabellen verzint
is precies hoe twee versies stilletjes uit elkaar gaan lopen.

## Op de server

```sh
npm ci
npm run build
node build
```

`adapter-node` levert een gewoon Node-proces. `kaartenjager-app.service` ernaast zet hem als
gebruikersservice neer; lees de kop van dat bestand voor wat je moet aanpassen.

| Omgevingsvariabele | Waarvoor |
|---|---|
| `KAARTENJAGER_DB` | Pad naar de database. Zonder deze valt hij terug op `~/.local/share/kaartenjager/kaartenjager.db` |
| `KAARTENJAGER_DISCORD_WEBHOOK` | Optionele omgevingswaarde voor vondstmeldingen bij «nu zoeken». Zet de webhook bij voorkeur in `[notify].discord_webhook` in de gedeelde configuratie zodat geplande rondes dezelfde bestemming gebruiken. |
| `PORT`, `HOST` | Waar hij luistert. Standaard 3000 op alle adressen |
| `TZ` | De tijdzone waarin tijdstippen getoond worden. Zonder deze staat alles in de tijdzone van de server, meestal UTC — en dan lijkt een ronde van net twee uur oud |
| `KAARTENJAGER_BIN` | Het programma dat de knop "nu zoeken" start. Standaard `~/.local/bin/kaartenjager` |
| `KAARTENJAGER_TRUSTED_ORIGINS` | Komma-gescheiden extra herkomsten die formulierposts mogen doen. Alleen nodig achter een reverse proxy |

## Testen

```sh
npm run check     # types
npm run smoke     # elke knop tegen de productiebouw, met een Origin-kop
```

Die tweede is er niet voor niets. De CSRF-controle van SvelteKit staat uit in ontwikkelmodus,
dus een knop die het met `npm run dev` doet kan in productie gewoon 403 geven — dat is precies
één keer gebeurd. `smoke.sh` start daarom de echte bouw en post zoals een browser dat doet.

## Geen inlog

Hij hangt achter het tailnet; wie daar binnen is mag alles. Een gebruikersnaam en wachtwoord
voor één gebruiker is werk zonder opbrengst. Dat betekent wel: **niet aan het open internet
hangen.**

## Wat hij met de database doet

Alles wat hij mag en moet staat in [`../docs/app-afspraken.md`](../docs/app-afspraken.md).
De korte versie:

- `PRAGMA busy_timeout = 5000` op de verbinding, anders faalt een klik die samenvalt met het
  wegschrijven van een ronde met `SQLITE_BUSY`.
- `PRAGMA user_version` controleren en weigeren bij een onbekend schema. Half werken op een
  schema dat je verkeerd begrijpt is erger dan niet werken.
- De hartslag bovenaan tonen. Een wachter die om is ziet er precies zo uit als een markt
  zonder koopjes, en dat is de gevaarlijkste storing die dit systeem kent.
- De grens op het aantal zoektermen in het formulier afdwingen, niet pas in de ronde.
