# Wat er veranderde

## 2.3.0, 30 november 2026: beeldbuizen op bieden komen door

- Op Marktplaats staat bijna elke beeldbuistelevisie op "Bieden" of "Bieden vanaf". Die
  advertenties vielen tot nu toe weg, omdat alleen een vaste prijs telde. Een onderdeelregel
  met `accept_bids = true` maakt er nu een goede deal van, nooit een topvondst. Discord en de
  app tonen "Bieden" of "Bieden vanaf €X" in plaats van €0.
- Videokaarten, computers en onderdelen zonder `accept_bids` laten bod-advertenties liggen,
  zoals voorheen.
- De database krijgt de kolom `listing.bidding` (schema 9). Een hercontrole leest de prijs van
  een bod-advertentie niet meer als vaste prijs.

## 2.2.7, 30 november 2026: een Intel Core m5 is geen Apple M5

- Een MacBook 12" uit 2016 met een Intel Core m5 werd herkend als Apple M5 en kreeg daardoor
  een CPU Mark van 26.772 en een ultra-melding. Een chipnaam direct na "Core" telt nu alleen
  voor een processor die zelf "Core" in zijn naam heeft.

## 2.2.6, 30 november 2026: de volle hercontrole komt weer aan de beurt

- Tussen de volle hercontroles door worden alleen de verse vondsten nagekeken. Die tussenronde
  zette ook de klok van de volle hercontrole gelijk, dus zolang er verse vondsten waren kwam
  die nooit. Oudere vondsten werden daardoor dagen niet nagekeken: verkochte advertenties
  bleven in de inbox staan en kaarten zonder beschrijving kregen geen CPU Mark.

## 2.2.5, 28 november 2026: filteren op CPU Mark

- Het filter in de inbox heeft een veld "CPU Mark vanaf". Een computer zonder bekende CPU Mark
  valt dan weg.

## 2.2.4, 28 november 2026: beschrijvingen die afvallen blijven bewaard

- Een Vinted-computer die na het lezen van zijn beschrijving afviel (te weinig geheugen, geen
  bekende processor) verloor die beschrijving weer. Elke ronde haalde hem daarom opnieuw op, en
  de twaalf opvragingen per ronde gingen op aan dezelfde afgevallen advertenties. Honderden
  laptops en MacBooks bleven zo zonder beschrijving en dus zonder CPU Mark. De beschrijving
  wordt nu bewaard, zodat de opvragingen naar advertenties gaan die nog wachten.

## 2.2.3, 28 november 2026: alle Pro- en Max-chips in de tabel

- De configuratie weigerde `Apple M1 Pro` naast `Apple M2 Pro`, omdat ze allebei op "Pro"
  eindigen. De controle op dubbele typenummers kijkt nu naar dezelfde woorden als de herkenning,
  dus bij een los woord als "Pro" ook het woord ervoor.

## 2.2.2, 28 november 2026: de CPU Mark op de kaart

- Elke computerkaart in de app noemt de CPU Mark van de herkende processor, naast de score per
  euro. De database bewaart hem in een nieuwe kolom `cpu_mark` (schema 8).
- Een MacBook Pro is geen M1 Pro meer: een losse naam als "Pro" of "Max" telt alleen met het
  woord ervoor, dus `Apple M1 Pro` en `Apple M1 Max` kunnen veilig in de processortabel.

## 2.2.1, 26 november 2026: geen alarm bij het begin van de dag

- De app sloeg om acht uur alarm, omdat de laatste ronde van gisteravond te lang geleden was.
  De stilte telt nu vanaf het begin van de dag, dus de eerste ronde krijgt dezelfde tijd als
  elke andere.

## 2.2.0, 25 november 2026: trappen, budget en filters

- Computers hebben drie trappen: goede deal, topvondst en ultra topvondst. `top_max_price` is
  het budget: daarboven is een computer nooit een topvondst, met die reden erbij.
  `ultra_score_per_euro` maakt van een topvondst binnen het budget een ultra topvondst. Een
  topvondst die ultra wordt meldt opnieuw.
- De inbox filtert op prijs, CPU Mark per euro, geheugen en trap. De filters blijven staan bij
  het wisselen van product.
- Je eigen machine uit `[reference_machine]` staat vast bovenaan de app.
- Schema 7: een vondst bewaart het geheugen dat de beoordeling las. Oude vondsten krijgen het
  geheugen uit het veld van Marktplaats; de rest pas als ze opnieuw beoordeeld worden, en tot dan
  vallen ze buiten het geheugenfilter.
- Hermes-skill 1.2.0: een oordeel over een computer kiest een van vier trappen in plaats van
  "redelijk".

## 2.1.6, 25 november 2026: vergelijken met je eigen machine

- `[reference_machine]` met een naam en een CPU Mark: elke gevonden mini-pc of laptop met een
  bekende processor zegt dan "1,4× zo snel als ZenBook (i7-8565U)".
- Voorbeeldconfiguratie: de CPU Marks nagekeken op cpubenchmark.net. De i3's van de mini-pc's
  stonden 27 tot 31% te laag.

## 2.1.5, 24 november 2026: een ondergrens voor computers

- `min_score_per_euro` op een `[[computer]]`: daaronder is het geen vondst, en zonder bekende
  processor ook niet. Een Vinted-advertentie blijft voorlopig staan tot de beschrijving gelezen
  is. Zonder deze regel verandert er niets.

## 2.1.4, 24 november 2026: minder rommel tussen de kaarten

- Koelers, lege dozen, adapters en kabels in het Frans, Duits, Italiaans, Spaans en Portugees
  worden geen videokaart meer. Een woord met `^` in `accessory_words` telt alleen aan het begin
  van de titel, zodat "RTX 2060, con scatola originale" een kaart blijft.
- Een kaartpatroon als "3090" past niet meer midden in een getal ("102B4030900").
- Voorbeeldconfiguratie: de beeldbuis sluit "crt gold", "karaat", "goud" en "gold" uit, want
  "9 crt Gold" is een horloge.

## 2.1.3, 24 november 2026: een OptiPlex is geen videokaart

- Een titel die een mini-pc-model noemt ("Dell OptiPlex 3060 Micro") is alleen een videokaart als
  er ook een kaartwoord als RTX of GeForce in staat. Eerder werd hij een topvondst RTX 3060.

## 2.1.2, 24 november 2026: doctor naast een lopende ronde

- `kaartenjager doctor` start Chromium op een eigen, tijdelijk profiel. Liep er tegelijk een ronde,
  dan faalde de browsertest met "Failed to create a ProcessSingleton", en haalde doctor het slot
  van de browser van die ronde weg.

## 2.1.1, 24 november 2026: oude configuratie met één product

- Een configuratie zonder `[[product]]` waar één `[[product]]` bij komt (bijvoorbeeld mini-pcs)
  houdt de producten die uit de oude lijsten kwamen. Eerder weigerde `check` haar met "Regel ...
  hoort bij product ..., maar dat product staat niet in de [[product]]-lijst", en vielen
  `card_search_terms` weg.

## 2.1.0, 24 november 2026: producten

- Zoeken per product (`[[product]]` in de configuratie). Elke regel hoort bij een product; een
  bestand zonder producten blijft werken (`docs/decisions/0001`).
- Elke vondst is een topvondst of een goede deal. Topvondsten van een product met `notify =
  true` gaan naar Discord, nu ook voor onderdelen (`docs/decisions/0002`).
- Beeldbuistelevisies van Vinted, waar geen afstand bekend is, verschijnen met
  `show_without_distance` als goede deal met het label "afstand onbekend".
- De app: een keuzebalk per product in de inbox, een pagina Producten om producten aan en uit
  te zetten, zoektermen per product (`docs/decisions/0003`).
- Schema 3, en met de meldingen schema 4 (`docs/database.md`). Het programma migreert zelf; **werk de app tegelijk bij**,
  want de app weigert een schema dat hij niet kent.
- Meldingen via een eigen Discord-webhook (`[notify] discord_webhook`): topvondsten noemen je
  (`mention_user_id`) zodat je telefoon trilt, goede deals van een product met `notify_deals`
  komen stil. Een vondst die Discord niet aannam wordt de volgende ronde opnieuw geprobeerd.
  Zonder webhook blijft de route via Hermes (`docs/decisions/0004`).
- Een product kan een eigen `push_below_market_percent` hebben (`docs/decisions/0005`), en
  `check` zegt per product hoe het meldt.
- Mini-pc's als product met een `[[computer]]`-regel: 16 GB in de advertentie als harde eis,
  CPU Mark per euro als score, topvondst vanaf 45. Schema 5 (`finding.score_per_euro`); de
  inbox van een product met scores staat op score per euro (`docs/decisions/0007`).
- Elke ronde onthoudt hoe lang hij duurde. De app toont dat onderaan en waarschuwt als een ronde
  langer duurt dan de helft van de tijd tussen twee rondes.
- Elk product heeft een kleur, onder Producten zelf te kiezen. Schema 6 (`product.color`).
- De hele kaart in de inbox opent de advertentie.
- Een processor die niet in de tabel staat heet bij naam, en de voorbeeldregel voor
  beeldbuizen vangt geen losse handleiding of zwart-wit-tv meer.

## 2.0.0 — 18 september 2026

### Waarom

Vinted beantwoordt `/api/v2/catalog/items` sinds september 2026 met HTTP 403. Dat eindpunt was de
enige manier waarop kaartenjager daar zocht, dus elke ronde leverde vanaf dat moment nul
Vinted-advertenties op — zonder dat er iets rood werd. Marktplaats had er geen last van.

### Wat er nu gebeurt

Vinted wordt bezocht via de gewone cataloguspagina `/catalog?search_text=...`, geladen in een echte
Chromium. Die pagina staat door de server ingevuld, dus er valt gewoon te lezen wat er staat — maar
pas nadat hij echt geladen is, en daar is een browser voor nodig.

Eén browser en één tabblad per ronde, zoektermen na elkaar, nooit parallel. Aansturing gaat over de
DevTools-pijp (`--remote-debugging-pipe`), dus zonder open netwerkpoort en zonder extra
bibliotheek.

**Geen stealth, geen CAPTCHA-omzeiling, geen vermomming.** Houdt Vinted ons tegen, dan stopt de
ronde daar en treedt de bestaande terugvalregeling in werking: 15, 30, 60, 120 minuten. De overige
bronnen draaien wel gewoon af.

De artikelpagina van Vinted gaat nog steeds gewoon over HTTP. Daar staat nog een
`application/ld+json`-blok met prijs, beschrijving en of hij verkocht is, en daar draait de
hercontrole op. Die kant is niet aangeraakt.

### Wat je moet installeren

Chromium. `pacman -S chromium`, `apt install chromium`, `dnf install chromium`, of
`apk add chromium` (zet dan ook `[browser] no_sandbox = true`). Google Chrome werkt ook.

Staat er geen browser, dan levert Vinted niets op, meldt de app dat, en draait Marktplaats gewoon
door. Er valt dan géén blokkade-strike: een ontbrekende browser is iets anders dan een bron die ons
tegenhoudt, en die twee vragen om een ander antwoord.

Controleren met `kaartenjager doctor`, uitproberen met `kaartenjager probe "rtx 3090"`.

### Nieuw

- `kaartenjager probe <zoekterm>` — één Vinted-zoekopdracht via de browser, met de uitkomstsoort,
  de HTTP-status, hoeveel rijen er stonden en hoeveel er te lezen waren. Schrijft niets weg, meldt
  niets, en raakt de database niet aan.
- `kaartenjager doctor` kijkt nu ook of er een browser is, of hij start, of de cataloguspagina
  laadt en of de ontleder er wat mee kan. Dat is de enige controle in dit programma die het netwerk
  aanraakt; hij kost een seconde of zes.
- `kaartenjager check` noemt of er een browser gevonden is. Alleen kijken, niet starten — `check`
  blijft snel en offline, en de exitcode verandert er niet door.
- `[browser]`-sectie in de configuratie: `enabled`, `executable`, `max_pages`, `page_timeout_ms`,
  `delay_between_pages_ms`, `round_budget_seconds`, `no_sandbox`, `profile_dir`. Alle acht hebben
  een standaard, dus een bestaande `kaartenjager.toml` blijft ongewijzigd laden.

### Wat je kwijtraakt

De cataloguspagina geeft minder mee dan de oude JSON-API:

| Veld | Hoe het nu zit |
|---|---|
| `posted_at` | Vervalt. Kwam uit de fotostempel; niets in het programma leest dit veld, en de app toont dan de eerste keer dat wíj hem zagen. Bestaande waarden blijven staan. |
| `view_count` | Vervalt. Stond in zoekresultaten altijd al op nul, en de app filterde die nullen er toch al uit. |
| `reserved` | Niet meer zichtbaar tijdens het zoeken. Komt bij de eerstvolgende hercontrole alsnog boven water. |
| `photo_count` | Het raster toont er één per rij, wat niets zegt. Staat daarom op nul (= onbekend) en wordt aangevuld zodra de beschrijving wordt opgehaald. |
| `seller` | Nieuw uit de artikelpagina; die wordt voor de beschrijving toch al opgehaald, dus het kost geen extra verzoek. |

De waarschuwing "geen foto's" is weg. Nul betekende nooit betrouwbaar "geen foto's" — ook
Marktplaats leest dat veld met een terugval op nul — dus die waarschuwing was niet waar te maken.
"Maar één foto" blijft, en klopt nu wel.

### Verder veranderd

- Het verzoekbudget heet nu *paginabezoeken*. Vinted telt per zoekterm mee voor `max_pages`
  pagina's in plaats van één verzoek. `check` en de ronde rekenen dat allebei met dezelfde functie
  uit, in plaats van met twee kopieën die uiteen kunnen lopen. De grens blijft 60.
- Een ronde duurt langer: ongeveer twee minuten bij vijftien zoektermen, tegen een paar seconden
  hiervoor. Ruim binnen het rondeslot van een kwartier en de cron van vijf minuten, maar het is een
  echte verandering. `round_budget_seconds` is de noodrem eronder.
- Het browserprofiel blijft tussen rondes staan. Driehonderd keer per dag als gloednieuwe bezoeker
  langskomen vanaf hetzelfde adres valt meer op dan één die terugkomt. Na een controlepagina wordt
  het profiel wél weggegooid — een vergiftigd koekje is het enige geval waarin schoon beginnen
  helpt.
- `kaartenjager.example.toml`: RTX 3090 meldt onder €1.000 (marktbereik 1.000–1.200) en RTX 3090 Ti
  onder €1.100 (marktbereik 1.100–1.300). De marktbereiken schoven mee omdat `alert_below` nooit
  boven `used_price_low` mag liggen. Dat is een fors wijder net dan de 700/950 hiervoor, dus reken
  op meer in de inbox. **Je eigen `~/.config/kaartenjager/kaartenjager.toml` wordt niet
  overschreven** — die krijgt hooguit een `kaartenjager.toml.new` ernaast.

### Wat niet verandert

- Het databaseschema blijft 2. Geen migratie, geen dataverlies, en de app hoeft niet mee.
- De opdrachten die de app gebruikt (`run`, `config path`, `check --config`) en die de Hermes-skill
  gebruikt (`reviews take|answer|fail`, `dossier`, `check`, `config apply`) zijn ongewijzigd.
- Zoektermen blijven door de app en de database beheerd; er wordt niets opnieuw uit TOML gezet.
- De Marktplaats-bron is niet aangeraakt.
- De CRT-regel (`crt`, `beeldbuis`, `trinitron`, binnen 45 km) is niet aangeraakt.

### Bijwerken vanaf 1.8 of 1.9

```sh
# 1. Chromium erbij, als hij er nog niet staat
apt install chromium        # of pacman -S chromium / dnf install chromium

# 2. Het programma bijwerken
curl -fsSL https://raw.githubusercontent.com/yelsed/kaartenjager/main/install.sh | sh

# 3. Nalopen
kaartenjager --version      # kaartenjager 2.0.0
kaartenjager doctor         # de regels browser, browser start en cataloguspagina
kaartenjager probe "rtx 3090"
```

Verder niets. De database blijft staan, je configuratie blijft staan, je zoektermen blijven aan.
De app hoeft niet opnieuw gebouwd te worden — het schema is niet veranderd.

Draai je `deploy.sh`, dan waarschuwt die voortaan als er geen Chromium staat, maar breekt hij er
niet op af.
