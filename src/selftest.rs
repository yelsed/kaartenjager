//! Checks that run on the server without touching the network, so a broken install shows up
//! immediately instead of as a watcher that quietly reports nothing.
//!
//! The fixtures are real responses captured on 24 August 2026 and are compiled in, so the
//! binary can verify itself anywhere.

use crate::config::{parse_settings, CardRule, Filters, PartRule, Settings};
use crate::db::Database;
use crate::filter::Sieve;
use crate::listing::{Confidence, Delivery, Finding, FindingKind, Listing, Rejection};
use crate::migrate;
use crate::pricing::{pattern_occurs, stated_memory_gb, stated_watts, PriceTable};
use crate::selfupdate;
use crate::sources::{marktplaats, vinted};
use std::path::{Path, PathBuf};
use std::time::Duration;

const VINTED_CATALOG: &str = include_str!("../tests/fixtures/vinted_catalog.html");
const VINTED_CATALOG_EMPTY: &str = include_str!("../tests/fixtures/vinted_catalog_leeg.html");
const VINTED_CATALOG_CHALLENGE: &str =
    include_str!("../tests/fixtures/vinted_catalog_controle.html");
const VINTED_CATALOG_CHANGED: &str =
    include_str!("../tests/fixtures/vinted_catalog_gewijzigd.html");
const MARKTPLAATS_FIXTURE: &str = include_str!("../tests/fixtures/marktplaats_search.json");
const VINTED_ITEM_PAGE: &str = include_str!("../tests/fixtures/vinted_item.html");
const MARKTPLAATS_ITEM_PAGE: &str = include_str!("../tests/fixtures/marktplaats_item.html");
const VINTED_ITEM_SOLD: &str = include_str!("../tests/fixtures/vinted_item_sold.html");

/// Een database zoals versie 1 hem achterliet, zonder gegevens. Migratiecontroles zetten er hun
/// eigen regels in.
const SCHEMA_ONE: &str = r#"
        PRAGMA user_version = 1;
        CREATE TABLE listing (
          key TEXT PRIMARY KEY, source TEXT NOT NULL, listing_id TEXT NOT NULL,
          title TEXT NOT NULL, url TEXT NOT NULL, description TEXT NOT NULL DEFAULT '',
          location TEXT NOT NULL DEFAULT '', seller TEXT NOT NULL DEFAULT '',
          condition TEXT NOT NULL DEFAULT '', delivery TEXT NOT NULL DEFAULT 'unknown',
          photo_count INTEGER NOT NULL DEFAULT 0, first_seen INTEGER NOT NULL,
          last_seen INTEGER NOT NULL, found_by_terms TEXT NOT NULL DEFAULT '[]',
          last_checked INTEGER, gone_checks INTEGER NOT NULL DEFAULT 0, gone_since INTEGER
        );
        CREATE TABLE price_point (
          key TEXT NOT NULL, seen_at INTEGER NOT NULL, price_cents INTEGER NOT NULL,
          asking_cents INTEGER NOT NULL, PRIMARY KEY (key, seen_at)
        );
        CREATE TABLE finding (
          key TEXT PRIMARY KEY, matched_as TEXT NOT NULL, kind TEXT NOT NULL,
          confidence TEXT NOT NULL, percent_under_market REAL, euros_under_market REAL,
          reasons TEXT NOT NULL, warnings TEXT NOT NULL, queue_note TEXT,
          became_a_find_at INTEGER NOT NULL, judged_at INTEGER NOT NULL,
          still_a_find INTEGER NOT NULL DEFAULT 1, left_find_at_price INTEGER,
          pushed_at INTEGER, pushed_at_price INTEGER
        );
        CREATE TABLE decision (
          key TEXT PRIMARY KEY, state TEXT NOT NULL, changed_at INTEGER NOT NULL,
          price_when_archived INTEGER, note TEXT
        );
        CREATE TABLE review_request (
          id INTEGER PRIMARY KEY AUTOINCREMENT, key TEXT NOT NULL,
          requested_at INTEGER NOT NULL, taken_at INTEGER, answered_at INTEGER,
          attempts INTEGER NOT NULL DEFAULT 0, verdict TEXT, recommendation TEXT,
          failed_reason TEXT
        );
        CREATE TABLE search_term (
          term TEXT PRIMARY KEY, kind TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1,
          added_at INTEGER NOT NULL, added_by TEXT NOT NULL DEFAULT 'app'
        );
        CREATE TABLE app_state (name TEXT PRIMARY KEY, value TEXT NOT NULL);
"#;

const TEST_CONFIG: &str = r#"
card_search_terms = ["rtx 3090"]
part_search_terms = ["voeding"]

[system]
psu_watts = 850
other_draw_watts = 155
psu_name = "RM850"

[case]
name = "4000D Airflow"
max_gpu_length_mm = 310
max_gpu_length_mm_after_work = 360
work_needed = "eerst de radiator naar boven verplaatsen"
free_slots = 7

[[card]]
name = "RTX 3090 Ti"
patterns = ["3090 ti", "3090ti"]
vram_gb = 24
bandwidth_gbs = 1008
tdp_watt = 450
length_mm_min = 285
length_mm_max = 340
slots_max = 3
used_price_low = 950
used_price_high = 1050
alert_below = 850
suspicious_below = 550

[[card]]
name = "RTX 3090"
patterns = ["3090"]
exclude_patterns = ["3090 ti", "3090ti"]
vram_gb = 24
bandwidth_gbs = 936
tdp_watt = 350
used_price_low = 750
used_price_high = 925
alert_below = 700
suspicious_below = 450

[[card]]
name = "RTX 3060 12GB"
patterns = ["3060"]
exclude_patterns = ["3060 ti"]
vram_gb = 12
tdp_watt = 170
used_price_low = 180
used_price_high = 230
alert_below = 150
suspicious_below = 90
require_memory_in_title = true

[[part]]
name = "Voeding 750W+"
patterns = ["voeding", "psu", "power supply"]
exclude_patterns = ["kabel", "cable", "snoer"]
min_watts = 700
alert_below = 90
suspicious_below = 30
note = "Let op 80 PLUS Gold en maximaal 180 mm lang."

[[part]]
name = "PCIe riser"
patterns = ["pcie riser", "riser kabel", "riser cable", "pci-e verleng"]
exclude_patterns = ["usb", "riser board", "riser card", "proliant", "poweredge"]
alert_below = 25
suspicious_below = 6
note = "Alleen PCIe 4.0 x16 is bruikbaar."
"#;

type Check = (&'static str, fn(&Settings) -> Result<(), String>);

pub fn run() -> bool {
    let settings = match parse_settings(TEST_CONFIG, Path::new("<zelftest>")) {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("FOUT  de ingebouwde testconfiguratie laadt niet: {error}");
            return false;
        }
    };
    let mut settings = settings;
    settings.hand_written_cards = settings.cards.iter().map(|card| card.name.clone()).collect();
    let settings = settings;

    if let Err(error) = settings.validate() {
        eprintln!("FOUT  de ingebouwde testconfiguratie is ongeldig: {error}");
        return false;
    }

    let checks: &[Check] = &[
        ("prijstabel kiest de juiste regel", check_matching),
        ("een Ti valt niet in de gewone regel", check_ti_not_plain),
        ("te duur blijft stil", check_too_expensive),
        ("onder de bodem geeft een waarschuwing", check_suspicious),
        ("verkeerde geheugengrootte wordt geweigerd", check_wrong_memory),
        ("ontbrekende geheugengrootte gaat naar de stapel", check_missing_memory),
        ("onbekend maar goedkoop gaat naar de stapel", check_unknown_card),
        ("onbekend met weinig geheugen blijft stil", check_unknown_card_needs_memory),
        ("voeding onder het wattage valt af", check_part_watts),
        ("voedingskabels tellen niet als voeding", check_psu_excludes_cables),
        ("geheugengrootte uit een titel lezen", check_memory_parsing),
        ("wattage uit een titel lezen", check_watts_parsing),
        ("vraagadvertentie wordt geweerd", check_wanted_filter),
        ("verkeerde categorie wordt geweerd", check_category_filter),
        ("toebehoren wordt geweerd", check_accessory_filter),
        ("beschrijving bepaalt het model niet", check_title_only_matching),
        ("ophalen wordt uit de beschrijving gelezen", check_pickup_from_description),
        ("dure ophaal-advertentie wordt gemeld, niet weggegooid", check_expensive_pickup_reported),
        ("kastmaten komen in de redenen", check_case_fit),
        ("kastoordeel klopt in beide richtingen", check_case_fit_reports_only_what_is_true),
        ("ophalen te ver weg wordt geweerd", check_pickup_filter),
        ("een ophaalregel weegt de afstand altijd", check_part_pickup_distance),
        ("Vinted-antwoord ontleden", check_vinted_parsing),
        ("Marktplaats-antwoord ontleden", check_marktplaats_parsing),
        ("Vinted rekent met de totaalprijs", check_vinted_total_price),
        ("prijsherziening laat een kleine stap door", check_review_accepts),
        ("prijsherziening weigert een grote stap", check_review_refuses_jump),
        ("prijsherziening weigert een model zonder bron", check_review_refuses_sourceless),
        ("prijsherziening weigert onlogische drempels", check_review_refuses_illogical),
        ("prijsherziening raakt jouw eigen regels niet aan", check_review_respects_user_file),
        ("automatische tabel groeit aan, vervangt niet", check_auto_table_accumulates),
        ("woordgrenzen bij letters, deelstring bij cijfers", check_word_boundaries),
        ("schema tweemaal openen breekt niets", check_schema_survives_reopening),
        ("een bestaande database migreert naar schema 2", check_migration_to_schema_two),
        ("velden die de catalogpagina niet meer geeft", check_vinted_catalog_velden),
        ("belangstelling wordt bijgehouden", check_interest_is_recorded),
        ("twee rondes tegelijk gaat niet", check_round_lock),
        ("een bron die ons tegenhoudt krijgt rust", check_source_backoff),
        ("zonder browser haakt alleen Vinted af", check_round_survives_a_missing_browser),
        ("403 blijft 403 langs elke weg", check_blocked_survives_every_path),
        ("403 op de cataloguspagina houdt ons tegen", check_blocked_page_is_blocked),
        ("een controlepagina houdt ons tegen", check_challenge_page_is_blocked),
        ("datadome op een gezonde pagina is geen blokkade", check_healthy_page_is_not_a_challenge),
        ("gewijzigde opmaak is geen blokkade", check_changed_markup_is_not_a_block),
        ("een lege zoekopdracht is geen storing", check_empty_search_is_not_a_problem),
        ("bedragen lezen in beide schrijfwijzen", check_price_parsing),
        ("onleesbare pagina's: verkocht of opmaakwijziging", check_unreadable_verdict),
        ("het wachtrij-vangnet herhaalt zich niet elke ronde", check_nag_does_not_repeat),
        ("waarnemingen alleen bij verandering", check_price_history_only_on_change),
        ("eenmalige velden overleven een ronde", check_one_time_fields_survive),
        ("niet langer interessant, en niet opnieuw nieuw", check_leaving_and_returning),
        ("verdwenen pas na twee hercontroles", check_gone_needs_two_checks),
        ("gereserveerd haalt de vondst uit de inbox", check_reserved_clears_finding),
        ("uitschieterdrempel laat 30% stil en 40% door", check_push_threshold),
        ("een regel die nooit kan melden wordt gemeld", check_silent_rule_is_reported),
        ("doctor stopt niet bij de eerste fout", check_doctor_keeps_going),
        ("een oude configuratie wordt producten", check_legacy_config_becomes_products),
        ("een regel naar een onbekend product wordt geweigerd", check_unknown_product_is_refused),
        ("een oude configuratie met één [[product]] erbij houdt haar producten", check_legacy_config_with_one_product),
        ("een beeldbuis: topvondst, goede deal of weg", check_crt_levels),
        ("een topvondst meldt alleen als zijn product dat zegt", check_part_top_find_notifies_per_product),
        ("een uitgezet product zoekt en meldt niets", check_disabled_product_is_quiet),
        ("een nieuw product krijgt zijn zoektermen één keer", check_new_product_seeds_once),
        ("een oude database krijgt producten", check_old_database_gets_products),
        ("het Discord-bericht is vijf regels", check_push_message),
        ("met een webhook: topvondst luid, deal stil, niets afgedrukt", check_webhook_delivery),
        ("een mislukte webhook laat de vondst ongemeld", check_webhook_failure_keeps_finding),
        ("zonder webhook drukt de ronde alleen topvondsten af", check_without_webhook_prints_tops),
        ("een product kiest zijn eigen drempel", check_product_threshold),
        ("een goede deal die topvondst wordt meldt alsnog", check_deal_that_becomes_top_is_loud),
        ("na de overgang naar schema 4 komt de achterstand niet in Discord", check_upgrade_stamps_backlog),
        ("na de overgang naar schema 6 heeft een product een kleur", check_upgrade_product_color),
        ("een lege KAARTENJAGER_DISCORD_WEBHOOK verbergt de configuratie niet", check_empty_webhook_variable),
        ("een onderdeel onder zijn bodem komt niet als goede deal in Discord", check_part_below_floor_stays_quiet),
        ("een Discord-bericht blijft onder de tweeduizend tekens", check_discord_message_length),
        ("een product dat alleen stil meldt, meldt ook zijn topvondsten stil", check_quiet_product_keeps_top_finds),
        ("een mini-pc met 16 GB en een sterke processor is een topvondst", check_computer_top_find),
        ("een MacBook Pro is geen M1 Pro, een M1 Pro wel", check_apple_chip_names),
        ("min_score_per_euro houdt zwakke en onbekende computers buiten de vondsten", check_computer_min_score),
        ("een computer wordt vergeleken met de eigen machine", check_reference_machine),
        ("een computer is ultra, top of deal naar score en budget", check_computer_tiers),
        ("een OptiPlex 3060 Micro is een mini-pc, geen RTX 3060", check_computer_model_is_no_card),
        ("buitenlandse koelers, dozen en adapters zijn geen kaart", check_foreign_accessories_are_no_card),
        ("een horloge van 9 karaat is geen beeldbuis", check_carat_gold_is_no_crt),
        ("een mini-pc zonder 16 GB valt af", check_computer_needs_memory),
        ("geheugen lezen: keuzes, repen, Go, en geen opslag", check_ram_parsing),
        ("een mini-pc met een onbekende processor is uitzoeken", check_computer_unknown_processor),
        ("de voorbeeldconfiguratie vangt geen handleiding als beeldbuis", check_example_crt_excludes),
        ("een mini-pc van Vinted wacht op zijn beschrijving", check_computer_waits_for_description),
        ("een afgevallen computer bewaart zijn beschrijving", check_rejected_keeps_description),
        ("een topvondst-mini-pc meldt luid met zijn score", check_computer_push_message),
        ("check zegt per product hoe het meldt", check_notify_summary),
        ("een ronde schrijft hoe lang hij duurde", check_round_duration_recorded),
        ("oplichterij haalt de drempel maar blijft uit Discord", check_below_floor_stays_quiet),
        ("één melding per advertentie, tien procent lager een tweede", check_push_once),
        ("tweemaal klikken geeft één verzoek", check_one_open_request),
        ("oppakken levert niet tweemaal hetzelfde verzoek", check_take_skips_in_flight),
        ("vastgelopen verzoek komt terug en faalt na drie pogingen", check_review_attempts),
        ("overgang uit de oude bestanden maakt geen herrie", check_migration_is_quiet),
        ("overgang herhalen streept niets weg", check_migration_repeats_safely),
        ("verse installatie begint niet met een lege inbox", check_fresh_install_keeps_first_round),
        ("hercontrole leest prijs en verkocht uit de pagina", check_recheck_parsing),
        ("hercontrole leest een echte Vinted-pagina", check_recheck_vinted_page),
        ("de verkoper komt van de artikelpagina", check_vinted_page_names_the_seller),
        ("een verkochte Vinted-pagina telt niet als aanwezig", check_sold_vinted_page),
        ("hercontrole leest een echte Marktplaats-pagina", check_recheck_marktplaats_page),
        ("Marktplaats-bieden komt door als bod", check_marktplaats_bidding),
        ("de zeef laat een bod zonder prijs door", check_sieve_lets_bids_through),
        ("een bod wordt alleen een vondst met accept_bids", check_bidding_needs_accept_bids),
        ("een bod blijft een bod in de database", check_bidding_survives_storage),
        ("een bod meldt als bieden en maar één keer", check_bidding_push),
    ];

    let mut failures = 0;
    for (name, check) in checks {
        match check(&settings) {
            Ok(()) => println!("ok    {name}"),
            Err(reason) => {
                failures += 1;
                println!("FOUT  {name}: {reason}");
            }
        }
    }

    if failures == 0 {
        println!("\nAlle {} controles geslaagd.", checks.len());
        true
    } else {
        println!("\n{failures} van de {} controles gefaald.", checks.len());
        false
    }
}

fn listing_with(title: &str, price: f64) -> Listing {
    Listing {
        source: "vinted".to_string(),
        listing_id: "1".to_string(),
        title: title.to_string(),
        price_euros: price,
        asking_price_euros: price,
        url: "https://example.invalid/1".to_string(),
        photo_count: 4,
        delivery: Delivery::ShippingAvailable,
        ..Listing::default()
    }
}

fn check_matching(settings: &Settings) -> Result<(), String> {
    let finding = PriceTable::new(settings)
        .judge(&listing_with("MSI RTX 3090 Ti Gaming X Trio 24GB", 820.0))
        .ok_or("een 3090 Ti van 820 hoort gemeld te worden")?;
    if finding.matched_as != "RTX 3090 Ti" {
        return Err(format!("herkend als {}", finding.matched_as));
    }
    if finding.reasons.len() < 3 {
        return Err(format!("maar {} redenen", finding.reasons.len()));
    }
    Ok(())
}

fn check_ti_not_plain(settings: &Settings) -> Result<(), String> {
    // A Ti at 820 is a bargain; the plain 3090 rule would have stayed silent there, so the
    // exclusion has to hold whatever the order in the file.
    let table = PriceTable::new(settings);
    let ti = table
        .judge(&listing_with("RTX 3090 Ti 24GB", 820.0))
        .ok_or("Ti van 820 werd niet gemeld")?;
    if ti.matched_as != "RTX 3090 Ti" {
        return Err(format!("Ti herkend als {}", ti.matched_as));
    }
    if table.judge(&listing_with("RTX 3090 24GB", 820.0)).is_some() {
        return Err("gewone 3090 van 820 werd gemeld, dat is marktprijs".into());
    }
    Ok(())
}

fn check_too_expensive(settings: &Settings) -> Result<(), String> {
    if PriceTable::new(settings)
        .judge(&listing_with("RTX 3090 Ti 24GB", 999.0))
        .is_some()
    {
        return Err("999 ligt boven de drempel van 850".into());
    }
    Ok(())
}

fn check_suspicious(settings: &Settings) -> Result<(), String> {
    let finding = PriceTable::new(settings)
        .judge(&listing_with("RTX 3090 Ti 24GB", 300.0))
        .ok_or("300 euro hoort gemeld te worden, met waarschuwing")?;
    if finding.confidence != Confidence::NeedsReview {
        return Err("onder de bodem hoort naar de stapel te gaan".into());
    }
    if finding.warnings.is_empty() {
        return Err("geen waarschuwing gegeven".into());
    }
    Ok(())
}

fn check_wrong_memory(settings: &Settings) -> Result<(), String> {
    if PriceTable::new(settings)
        .judge(&listing_with("RTX 3060 8GB", 120.0))
        .is_some()
    {
        return Err("de 8GB-uitvoering is een andere, goedkopere kaart".into());
    }
    if PriceTable::new(settings)
        .judge(&listing_with("RTX 3060 12GB", 120.0))
        .is_none()
    {
        return Err("de 12GB-uitvoering van 120 hoort wel gemeld te worden".into());
    }
    Ok(())
}

fn check_missing_memory(settings: &Settings) -> Result<(), String> {
    let finding = PriceTable::new(settings)
        .judge(&listing_with("RTX 3060 videokaart", 120.0))
        .ok_or("zonder maat in de titel hoort hij alsnog gemeld te worden")?;
    if finding.confidence != Confidence::NeedsReview {
        return Err("hoort met een vlag naar de stapel".into());
    }
    if finding.queue_note.is_none() {
        return Err("geen notitie voor de beoordelaar".into());
    }
    Ok(())
}

fn check_unknown_card(settings: &Settings) -> Result<(), String> {
    let finding = PriceTable::new(settings)
        .judge(&listing_with("Sapphire Radeon RX 6800 XT 16GB", 180.0))
        .ok_or("een goedkope kaart met veel geheugen hoort naar de stapel")?;
    if finding.matched_as != "Onbekend model" {
        return Err(format!("herkend als {}", finding.matched_as));
    }
    if !finding.should_queue() {
        return Err("hoort op de stapel te belanden".into());
    }
    if PriceTable::new(settings)
        .judge(&listing_with("Sapphire Radeon RX 6800 XT 16GB", 400.0))
        .is_some()
    {
        return Err("400 euro is niet opvallend goedkoop voor een onbekend model".into());
    }
    Ok(())
}

fn check_part_watts(settings: &Settings) -> Result<(), String> {
    let table = PriceTable::new(settings);
    if table
        .judge(&listing_with("Corsair voeding 450W", 60.0))
        .is_some()
    {
        return Err("450 W ligt onder de ingestelde 700 W".into());
    }
    let big = table
        .judge(&listing_with("Corsair RM850 voeding 850W", 60.0))
        .ok_or("een 850 W-voeding van 60 euro hoort gemeld te worden")?;
    if big.matched_as != "Voeding 750W+" {
        return Err(format!("herkend als {}", big.matched_as));
    }
    let vague = table
        .judge(&listing_with("Corsair voeding modulair", 60.0))
        .ok_or("zonder wattage hoort hij naar de stapel, niet weggegooid")?;
    if !vague.should_queue() {
        return Err("zonder wattage hoort hij op de stapel".into());
    }
    Ok(())
}

fn check_psu_excludes_cables(settings: &Settings) -> Result<(), String> {
    let table = PriceTable::new(settings);
    // A live round reported five power cables as power supplies.
    let cables = [
        "Hama SATA Power Supply Cable - neu OVP",
        "PC voedingskabel",
        "2 Voedingskabels",
    ];
    for title in cables {
        if table.judge(&listing_with(title, 4.0)).is_some() {
            return Err(format!("\"{title}\" werd als voeding gemeld"));
        }
    }
    // A stated wattage below the minimum must be rejected, not treated as unknown.
    if table
        .judge(&listing_with("Witpowly S-1501X 150W Voeding", 53.0))
        .is_some()
    {
        return Err("een 150 W-voeding ligt onder de ingestelde 700 W".into());
    }
    Ok(())
}

fn check_memory_parsing(_settings: &Settings) -> Result<(), String> {
    let cases: [(&str, Option<u32>); 6] = [
        ("RTX 3090 24GB", Some(24)),
        ("RTX 3090 24 GB Trinity", Some(24)),
        ("RTX 3060 8gb", Some(8)),
        ("RTX 3090", None),
        // 3090 is not a capacity, and 2022 is a year.
        ("MSI 3090 uit 2022", None),
        ("RTX 4060 Ti 16GB", Some(16)),
    ];
    for (title, expected) in cases {
        let found = stated_memory_gb(title);
        if found != expected {
            return Err(format!("\"{title}\" gaf {found:?}, verwacht {expected:?}"));
        }
    }
    Ok(())
}

fn check_watts_parsing(_settings: &Settings) -> Result<(), String> {
    let cases: [(&str, Option<u32>); 4] = [
        ("Corsair RM850 850W", Some(850)),
        ("be quiet 1200 W Platinum", Some(1200)),
        ("Corsair voeding modulair", None),
        // 120 is a fan size, not a power supply rating.
        ("ventilator 120mm", None),
    ];
    for (title, expected) in cases {
        let found = stated_watts(title);
        if found != expected {
            return Err(format!("\"{title}\" gaf {found:?}, verwacht {expected:?}"));
        }
    }
    Ok(())
}

fn check_wanted_filter(_settings: &Settings) -> Result<(), String> {
    // Straight out of the live sample: someone who wants a 3090, not one for sale.
    let filters = Filters::default();
    let sieve = Sieve::new(&filters);
    let wanted = Listing {
        title: "RTX4070 Super ruilen tegen RTX3090".to_string(),
        price_euros: 500.0,
        ..listing_with("", 500.0)
    };
    match sieve.check(&wanted) {
        Err(Rejection::WantedAdvertisement(_)) => Ok(()),
        other => Err(format!("werd niet geweerd: {other:?}")),
    }
}

fn check_category_filter(settings: &Settings) -> Result<(), String> {
    let table = PriceTable::new(settings);

    // A listing Marktplaats files somewhere else is not the card, whatever the title says.
    let elsewhere = Listing {
        categories: vec!["other_computer_and_software".to_string()],
        ..listing_with("RTX 3090 Ti 24GB", 800.0)
    };
    if table.judge(&elsewhere).is_some() {
        return Err("verkeerde categorie werd als kaart gemeld".into());
    }

    let right = Listing {
        categories: vec!["graphic_cards".to_string()],
        ..listing_with("RTX 3090 Ti 24GB", 800.0)
    };
    if table.judge(&right).is_none() {
        return Err("juiste categorie werd ten onrechte geweerd".into());
    }

    // Vinted sends no categories at all; absence must not mean rejection.
    if table
        .judge(&listing_with("RTX 3090 Ti 24GB", 800.0))
        .is_none()
    {
        return Err("zonder categorie hoort hij door te mogen".into());
    }

    // A power supply is filed elsewhere by definition, and the earlier version of this rule
    // threw away every part on Marktplaats.
    let psu = Listing {
        categories: vec!["computer_components".to_string()],
        ..listing_with("Corsair RM850 voeding 850W", 60.0)
    };
    if table.judge(&psu).is_none() {
        return Err("een voeding werd geweerd omdat hij geen videokaart is".into());
    }
    Ok(())
}

fn check_accessory_filter(settings: &Settings) -> Result<(), String> {
    let table = PriceTable::new(settings);

    // Every one of these came out of a live round as a false positive: they carry a model
    // number in the title but are a water block, an empty box, a dead card or a statue.
    let rejects = [
        "Wasserkühlung für die Grafikkarte GeForce RTX 3090",
        "Watercool waterblock HeatKiller V Pro-Ultra RTX 4090 StriX",
        "Boite vide / Caja vacia Asus Rog Strix RTX 4090",
        "2x RTX 4090 HS Pour pièces",
        "Bloques Barrow para RTX 4090",
        "Disipador / Cooler Nvidia GeForce RTX 5090FE",
        "Miniatura modellino PC Gaming Rog Hyperion rtx 5090",
        "Nvidia GeForce RTX 5090 Founders Edition - Replica 1:1 (Statue)",
        "Rtx 4090 GeForce kfa2 senza chip in buono stato",
        "Original cooling system from an Asus Rog Strix GeForce RTX 4090",
        "Asus rog xg Mobile RTX 4090 16 Go GDDR6 (GC33Y)",
        "RTX 4090 Laptop GPU 16GB",
    ];
    for title in rejects {
        if table.judge(&listing_with(title, 100.0)).is_some() {
            return Err(format!("\"{title}\" werd als kaart gemeld"));
        }
    }

    // A real card must still pass.
    if table
        .judge(&listing_with("MSI RTX 3090 Ti Gaming X Trio 24GB", 800.0))
        .is_none()
    {
        return Err("een echte kaart werd geweerd".into());
    }

    // A riser cable is supposed to say "cable", so the part rules must survive the filter.
    if table
        .judge(&listing_with("TT Gaming Riser Cable PCI-E 3.0 X16 200mm", 16.0))
        .is_none()
    {
        return Err("een riserkabel werd geweerd door het toebehoren-filter".into());
    }
    Ok(())
}

fn check_title_only_matching(settings: &Settings) -> Result<(), String> {
    let table = PriceTable::new(settings);

    // A live round reported a "PNY GeForce RTX 5080" as a 5090 because its description
    // compared the two. The description decides nothing about what is being sold.
    let confusing = Listing {
        title: "PNY GeForce RTX 5080 16GB Triple Fan Videokaart".to_string(),
        description: "Sneller dan een RTX 3090, bijna een 3090 ti waardig".to_string(),
        price_euros: 600.0,
        asking_price_euros: 600.0,
        ..listing_with("", 600.0)
    };
    if let Some(finding) = table.judge(&confusing) {
        if finding.matched_as.contains("3090") {
            return Err(format!(
                "beschrijving bepaalde het model: herkend als {}",
                finding.matched_as
            ));
        }
    }
    Ok(())
}

fn check_unknown_card_needs_memory(settings: &Settings) -> Result<(), String> {
    let table = PriceTable::new(settings);

    // Without a memory floor every old card at its ordinary price becomes a notification;
    // a live round produced 112 of them.
    if table.judge(&listing_with("GTX 1050ti", 42.0)).is_some() {
        return Err("een 1050 Ti van 42 euro is gewone marktprijs, geen vondst".into());
    }
    if table.judge(&listing_with("GTX 1660", 79.0)).is_some() {
        return Err("een 1660 zonder geheugenmaat hoort stil te blijven".into());
    }
    if table.judge(&listing_with("Rtx 2060 6GB", 158.0)).is_some() {
        return Err("6 GB ligt onder de vloer van 12 GB".into());
    }
    // Plenty of memory for little money is exactly what should reach the queue.
    if table
        .judge(&listing_with("Radeon RX 6800 XT 16GB", 180.0))
        .is_none()
    {
        return Err("16 GB voor 180 euro hoort wel op de stapel".into());
    }
    Ok(())
}

fn check_pickup_from_description(_settings: &Settings) -> Result<(), String> {
    let words = Filters::default().pickup_words;

    // Straight out of the live listing that started this: a card that looked shippable on
    // Vinted and said "remise en main propre" in its own description.
    let cases = [
        ("Remise en main propre refuse toute autre offre", true),
        ("Alleen ophalen in Amsterdam", true),
        ("Nur Abholung, kein Versand", true),
        ("Solo ritiro a mano", true),
        ("Pickup only please", true),
        ("Carte vendue soigneusement emballée, envoi rapide", false),
        ("Wordt netjes verpakt verstuurd", false),
    ];
    for (description, expected) in cases {
        let mut listing = listing_with("RTX 4090", 1200.0);
        listing.description = description.to_string();
        let found = crate::detail::apply_pickup(&mut listing, &words).is_some();
        if found != expected {
            return Err(format!("\"{description}\" gaf {found}, verwacht {expected}"));
        }
        if expected && !matches!(listing.delivery, Delivery::PickupOnly) {
            return Err(format!("\"{description}\" zette de bezorgwijze niet om"));
        }
    }
    Ok(())
}

fn check_expensive_pickup_reported(_settings: &Settings) -> Result<(), String> {
    let filters = Filters::default();
    let sieve = Sieve::new(&filters);

    // A cheap part far away is genuinely useless.
    let cheap = Listing {
        delivery: Delivery::PickupOnly,
        distance_km: Some(700.0),
        ..listing_with("Computer voeding", 20.0)
    };
    if !matches!(sieve.check(&cheap), Err(Rejection::PickupTooFar(_))) {
        return Err("een voeding van 20 euro op 700 km hoort te vervallen".into());
    }

    // A card worth over a thousand is worth knowing about even if collecting it is awkward.
    let valuable = Listing {
        delivery: Delivery::PickupOnly,
        distance_km: Some(700.0),
        ..listing_with("RTX 4090", 1200.0)
    };
    if sieve.check(&valuable).is_err() {
        return Err("een kaart van 1200 euro hoort gemeld te worden, ook bij alleen ophalen".into());
    }
    Ok(())
}

fn check_case_fit(settings: &Settings) -> Result<(), String> {
    let table = PriceTable::new(settings);

    // The test case takes 310 mm today and 360 mm once the radiator moves. A 3090 Ti runs
    // 285–340 mm, so the short variants fit now and the long ones do not: the report has to
    // say that rather than claim it fits on the strength of work nobody has done.
    let finding = table
        .judge(&listing_with("MSI RTX 3090 Ti Gaming X Trio 24GB", 800.0))
        .ok_or("verwachtte een vondst")?;
    let joined = finding.reasons.join(" | ");

    if !joined.contains("mm") {
        return Err(format!("geen maatregel in de redenen: {joined}"));
    }
    if !joined.contains("VRAAG WELK MODEL") {
        return Err(format!(
            "285-340 mm tegen 310 mm nu hoort om het model te vragen: {joined}"
        ));
    }
    if !joined.contains("310") || !joined.contains("360") {
        return Err(format!("beide maten horen genoemd te worden: {joined}"));
    }
    if !joined.contains("radiator") {
        return Err(format!("het benodigde werk hoort erbij te staan: {joined}"));
    }
    Ok(())
}

fn check_case_fit_reports_only_what_is_true(settings: &Settings) -> Result<(), String> {
    let mut narrow = settings.clone();
    // A case that already takes everything must simply say so.
    if let Some(profile) = narrow.computer_case.as_mut() {
        profile.max_gpu_length_mm = 400;
        profile.max_gpu_length_mm_after_work = 400;
    }
    let finding = PriceTable::new(&narrow)
        .judge(&listing_with("MSI RTX 3090 Ti Gaming X Trio 24GB", 800.0))
        .ok_or("verwachtte een vondst")?;
    let joined = finding.reasons.join(" | ");
    if joined.contains("VRAAG WELK MODEL") || joined.contains("PAST NIET") {
        return Err(format!("400 mm neemt elke uitvoering; geen twijfel nodig: {joined}"));
    }

    // And a case too small for even the shortest variant must say that plainly.
    let mut tiny = settings.clone();
    if let Some(profile) = tiny.computer_case.as_mut() {
        profile.max_gpu_length_mm = 200;
        profile.max_gpu_length_mm_after_work = 220;
    }
    let finding = PriceTable::new(&tiny)
        .judge(&listing_with("MSI RTX 3090 Ti Gaming X Trio 24GB", 800.0))
        .ok_or("verwachtte een vondst")?;
    if !finding.reasons.join(" | ").contains("PAST NIET") {
        return Err("220 mm neemt geen 285 mm; dat hoort er hard te staan".into());
    }
    Ok(())
}

fn check_pickup_filter(_settings: &Settings) -> Result<(), String> {
    let filters = Filters::default();
    let sieve = Sieve::new(&filters);

    let far = Listing {
        delivery: Delivery::PickupOnly,
        distance_km: Some(180.0),
        ..listing_with("PCIe riser kabel", 20.0)
    };
    if !matches!(sieve.check(&far), Err(Rejection::PickupTooFar(_))) {
        return Err("180 km ophalen hoort geweerd te worden".into());
    }

    let near = Listing {
        delivery: Delivery::PickupOnly,
        distance_km: Some(12.0),
        ..listing_with("PCIe riser kabel", 20.0)
    };
    if sieve.check(&near).is_err() {
        return Err("12 km ophalen hoort door te mogen".into());
    }
    Ok(())
}

/// De gewone zeef weegt de afstand alleen bij "alleen ophalen". Een beeldbuistelevisie staat
/// vaak op "ophalen of verzenden" omdat de verkoper dat uit gewoonte aanvinkt, en werd
/// daardoor uit heel Nederland gemeld. Deze regel is precies dat gat.
fn check_part_pickup_distance(settings: &Settings) -> Result<(), String> {
    let mut aangepast = settings.clone();
    aangepast.parts = vec![PartRule {
        name: "Beeldbuistelevisie".to_string(),
        patterns: vec!["crt".to_string()],
        exclude_patterns: Vec::new(),
        require_all: Vec::new(),
        min_watts: None,
        max_pickup_km: Some(45.0),
        alert_below: 150.0,
        suspicious_below: 1.0,
        note: String::new(),
        show_without_distance: false,
        accept_bids: false,
        product: Some("beeldbuistelevisie".to_string()),
    }];
    let table = PriceTable::new(&aangepast);

    // Verzendbaar volgens de advertentie, maar 180 km verderop: de gewone zeef laat hem door
    // en deze regel hoort hem alsnog te weren.
    let ver = Listing {
        delivery: Delivery::ShippingAvailable,
        distance_km: Some(180.0),
        ..listing_with("Sony CRT televisie", 40.0)
    };
    if table.judge(&ver).is_some() {
        return Err("een televisie op 180 km hoort geen vondst te zijn".into());
    }

    let dichtbij = Listing {
        delivery: Delivery::ShippingAvailable,
        distance_km: Some(18.0),
        ..listing_with("Sony CRT televisie", 40.0)
    };
    let vondst = table
        .judge(&dichtbij)
        .ok_or("een televisie op 18 km hoort wel een vondst te zijn")?;
    if !vondst.reasons.iter().any(|reden| reden.contains("18 km")) {
        return Err("de afstand hoort bij de redenen te staan".into());
    }

    // Zonder afstand is niet te zeggen of je ervoor moet rijden. Dat is bij Vinted altijd zo.
    let onbekend = Listing {
        distance_km: None,
        ..listing_with("Sony CRT televisie", 40.0)
    };
    if table.judge(&onbekend).is_some() {
        return Err("zonder afstand hoort een ophaalregel niets te melden".into());
    }

    // En een regel die op afstand zeeft zonder postcode gooit alles weg zonder dat het
    // opvalt; daar hoort `check` op te struikelen in plaats van stil te blijven.
    aangepast.filters.postcode = String::new();
    if aangepast.validate().is_ok() {
        return Err("afstand zeven zonder postcode hoort geweigerd te worden".into());
    }
    Ok(())
}

fn check_vinted_parsing(_settings: &Settings) -> Result<(), String> {
    let (listings, rijen) = vinted::parse_catalog(VINTED_CATALOG, "www.vinted.nl");

    // Zeven rijen staan er, zes zijn te lezen: bij de zevende is de prijs eruit geknipt. Eén
    // kapotte advertentie hoort de andere zes niet mee te nemen.
    if rijen != 7 {
        return Err(format!("{rijen} rijen gezien, zeven verwacht"));
    }
    if listings.len() != 6 {
        return Err(format!("{} advertenties gelezen, zes verwacht", listings.len()));
    }
    if listings.iter().any(|listing| listing.listing_id == "9000000007") {
        return Err("de rij zonder prijs hoorde overgeslagen te worden".into());
    }

    if listings.is_empty() {
        return Err("geen enkele advertentie uit het opgeslagen antwoord".into());
    }
    for listing in &listings {
        if listing.title.is_empty() {
            return Err("advertentie zonder titel".into());
        }
        if listing.price_euros <= 0.0 {
            return Err(format!("\"{}\" heeft geen prijs", listing.title));
        }
        if !listing.url.starts_with("https://") {
            return Err(format!("\"{}\" heeft geen bruikbare URL", listing.title));
        }
        if !listing.key().starts_with("vinted:") {
            return Err("sleutel mist de bron".into());
        }
    }
    Ok(())
}

fn check_marktplaats_parsing(_settings: &Settings) -> Result<(), String> {
    let body: serde_json::Value =
        serde_json::from_str(MARKTPLAATS_FIXTURE).map_err(|error| error.to_string())?;
    let listings = marktplaats::parse_search(&body);

    if listings.is_empty() {
        return Err("geen enkele advertentie uit het opgeslagen antwoord".into());
    }

    let with_description = listings
        .iter()
        .filter(|listing| !listing.description.is_empty())
        .count();
    if with_description == 0 {
        return Err("geen enkele beschrijving meegekomen, terwijl die er hoort te zijn".into());
    }

    let with_category = listings
        .iter()
        .filter(|listing| listing.categories.iter().any(|name| name == "graphic_cards"))
        .count();
    if with_category == 0 {
        return Err("geen enkele advertentie kreeg de categorie graphic_cards".into());
    }

    let with_delivery = listings
        .iter()
        .filter(|listing| !matches!(listing.delivery, Delivery::Unknown))
        .count();
    if with_delivery == 0 {
        return Err("bezorgwijze werd nergens gelezen".into());
    }

    for listing in &listings {
        if listing.price_euros <= 0.0 && !listing.bidding {
            return Err(format!("\"{}\" kwam door met prijs 0", listing.title));
        }
        if !listing.url.starts_with("https://www.marktplaats.nl/") {
            return Err(format!("\"{}\" heeft een rare URL", listing.title));
        }
    }
    Ok(())
}

fn check_vinted_total_price(_settings: &Settings) -> Result<(), String> {
    let (listings, _) = vinted::parse_catalog(VINTED_CATALOG, "www.vinted.nl");

    // Buyer protection is not optional, so the total is the only number comparable to a
    // Marktplaats price. Getting this wrong flatters every Vinted listing by a few percent.
    let with_fees = listings.iter().find(|listing| listing.has_fees());
    let Some(listing) = with_fees else {
        return Err("geen enkele advertentie had kopersbescherming, verwacht wel".into());
    };
    if listing.price_euros <= listing.asking_price_euros {
        return Err("totaalprijs ligt niet boven de vraagprijs".into());
    }
    Ok(())
}

fn sample_card() -> CardRule {
    CardRule {
        name: "RTX 3090 Ti".to_string(),
        patterns: vec!["3090 ti".to_string()],
        exclude_patterns: Vec::new(),
        vram_gb: 24.0,
        bandwidth_gbs: 1008,
        tdp_watt: 450,
        used_price_low: 950.0,
        used_price_high: 1050.0,
        alert_below: 850.0,
        suspicious_below: 550.0,
        require_memory_in_title: false,
        length_mm_min: 0,
        length_mm_max: 0,
        slots_max: 0,
        source: None,
        product: None,
    }
}

fn check_review_accepts(settings: &Settings) -> Result<(), String> {
    // Run against a table the user did not hand-write, so the merge rules do not mask the
    // thing being tested.
    let mut open_settings = settings.clone();
    open_settings.hand_written_cards.clear();

    let mut proposal = sample_card();
    proposal.used_price_low = 890.0; // -6%
    proposal.used_price_high = 990.0;
    proposal.alert_below = 800.0;

    let review = selfupdate::review(&open_settings, &[proposal]);
    if !review.refused.is_empty() {
        return Err(format!("geweigerd: {:?}", review.refused));
    }
    if review.applied.len() != 3 {
        return Err(format!("{} wijzigingen, verwacht 3", review.applied.len()));
    }
    Ok(())
}

fn check_review_refuses_jump(settings: &Settings) -> Result<(), String> {
    let mut open_settings = settings.clone();
    open_settings.hand_written_cards.clear();
    let settings = &open_settings;

    let mut proposal = sample_card();
    proposal.used_price_low = 600.0; // -37%
    proposal.used_price_high = 700.0;

    let review = selfupdate::review(settings, &[proposal]);
    if review.refused.is_empty() {
        return Err("een stap van -37% hoort geweigerd te worden".into());
    }
    if !review.applied.is_empty() {
        return Err("er werd toch iets toegepast".into());
    }
    Ok(())
}

fn check_review_refuses_sourceless(settings: &Settings) -> Result<(), String> {
    let newcomer = CardRule {
        name: "RX 6800 XT".to_string(),
        patterns: vec!["6800 xt".to_string()],
        used_price_low: 300.0,
        used_price_high: 380.0,
        alert_below: 260.0,
        suspicious_below: 150.0,
        vram_gb: 16.0,
        source: None,
        ..sample_card()
    };

    let review = selfupdate::review(settings, &[newcomer.clone()]);
    if review.refused.is_empty() {
        return Err("een nieuw model zonder bron hoort geweigerd te worden".into());
    }

    let with_source = CardRule {
        source: Some("14 advertenties op Marktplaats en Vinted, mediaan 340".to_string()),
        ..newcomer
    };
    let review = selfupdate::review(settings, &[with_source]);
    if review.added.is_empty() {
        return Err(format!("mét bron alsnog geweigerd: {:?}", review.refused));
    }
    Ok(())
}

fn check_review_respects_user_file(settings: &Settings) -> Result<(), String> {
    // A hand-written card must be reported as untouched, never as applied: saying "applied"
    // for a change that the merge then discards is worse than saying nothing.
    let mut proposal = sample_card();
    proposal.used_price_low = 890.0;
    proposal.alert_below = 800.0;

    let review = selfupdate::review(settings, &[proposal]);
    if !review.applied.is_empty() {
        return Err("een handgeschreven regel werd als gewijzigd gemeld".into());
    }
    if review.user_owned.is_empty() {
        return Err("er werd niet gemeld dat de regel van de gebruiker is".into());
    }
    Ok(())
}

fn check_auto_table_accumulates(settings: &Settings) -> Result<(), String> {
    // A week that proposes nothing about a model must leave it standing. Writing only the
    // accepted rules of the current week silently dropped everything earlier weeks learned.
    let directory = std::env::temp_dir().join(format!(
        "kaartenjager-selftest-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;

    let first = CardRule {
        name: "RX 6800 XT".to_string(),
        patterns: vec!["6800 xt".to_string()],
        vram_gb: 16.0,
        used_price_low: 300.0,
        used_price_high: 380.0,
        alert_below: 260.0,
        suspicious_below: 150.0,
        source: Some("14 advertenties, mediaan 340".to_string()),
        ..sample_card()
    };
    let second = CardRule {
        name: "RTX 2070 Super".to_string(),
        patterns: vec!["2070 super".to_string()],
        vram_gb: 8.0,
        used_price_low: 150.0,
        used_price_high: 200.0,
        alert_below: 130.0,
        suspicious_below: 70.0,
        source: Some("18 advertenties, mediaan 175".to_string()),
        ..sample_card()
    };

    let mut table = settings.clone();
    table.hand_written_cards = table.cards.iter().map(|card| card.name.clone()).collect();

    let review = selfupdate::review(&table, &[first.clone()]);
    selfupdate::apply(&directory, &table, &[first.clone()], &review, "2026-08-25")
        .map_err(|error| error.to_string())?;

    // Week two loads what week one wrote, exactly as the real merge does.
    table.cards.push(first.clone());
    let review = selfupdate::review(&table, &[second.clone()]);
    selfupdate::apply(&directory, &table, &[second.clone()], &review, "2026-09-01")
        .map_err(|error| error.to_string())?;

    let written = std::fs::read_to_string(directory.join("cards.auto.toml"))
        .map_err(|error| error.to_string())?;
    let _ = std::fs::remove_dir_all(&directory);

    if !written.contains("RX 6800 XT") {
        return Err("het model van week 1 is verdwenen na week 2".into());
    }
    if !written.contains("RTX 2070 Super") {
        return Err("het model van week 2 is niet weggeschreven".into());
    }
    Ok(())
}

fn check_review_refuses_illogical(settings: &Settings) -> Result<(), String> {
    let mut open_settings = settings.clone();
    open_settings.hand_written_cards.clear();
    let settings = &open_settings;

    let mut proposal = sample_card();
    // A threshold above the market price would report ordinary prices as bargains.
    proposal.alert_below = 1000.0;

    let review = selfupdate::review(settings, &[proposal]);
    if review.refused.is_empty() {
        return Err("alert_below boven used_price_low hoort geweigerd te worden".into());
    }
    Ok(())
}


// ---------------------------------------------------------------------------------------
// De database. Alles hieronder draait op een tijdelijk bestand, zonder netwerk.
// ---------------------------------------------------------------------------------------

fn scratch_directory(name: &str) -> Result<PathBuf, String> {
    let directory = std::env::temp_dir().join(format!(
        "kaartenjager-selftest-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    Ok(directory)
}

fn scratch_database(name: &str) -> Result<(Database, PathBuf), String> {
    let directory = scratch_directory(name)?;
    let database = Database::open(&directory.join("kaartenjager.db"))?;
    Ok((database, directory))
}

fn sample_listing(id: &str, price: f64) -> Listing {
    Listing {
        source: "vinted".to_string(),
        listing_id: id.to_string(),
        title: "RTX 4090 Gigabyte Windforce".to_string(),
        url: format!("https://www.vinted.nl/items/{id}"),
        price_euros: price,
        asking_price_euros: price,
        ..Listing::default()
    }
}

fn sample_finding(id: &str, price: f64, percent_under_market: f64) -> Finding {
    Finding {
        memory_gb: None,
        listing: sample_listing(id, price),
        matched_as: "RTX 4090".to_string(),
        kind: FindingKind::Card,
        product: "videokaarten".to_string(),
        level: crate::listing::Level::Top,
        confidence: Confidence::Clear,
        percent_under_market: Some(percent_under_market),
        euros_under_market: Some(1800.0 - price),
        score_per_euro: None,
        cpu_mark: None,
        reasons: vec!["onder de markt".to_string()],
        warnings: Vec::new(),
        queue_note: None,
    }
}

fn store(database: &Database, finding: &Finding, now: i64) -> Result<(), String> {
    database.record_listing(&finding.listing, &["rtx 4090".to_string()], now)?;
    database.record_finding(finding, now)
}

/// "borstvoeding" bevat "voeding", en daardoor kwam er een boek over borstvoeding in de
/// resultaten. Modelnummers hebben juist de omgekeerde regel nodig.
fn check_word_boundaries(_settings: &Settings) -> Result<(), String> {
    let letters_need_boundaries = [
        ("borstvoeding 850w", "voeding", false),
        ("kattenvoeding 3kg", "voeding", false),
        ("voedingssupplement", "voeding", false),
        ("corsair voeding 850w", "voeding", true),
        ("nieuwe psu 750w", "psu", true),
        ("psufan vervanger", "psu", false),
        ("pcie riser cable 300mm", "riser", true),
        // Meervouden zijn hetzelfde woord. Sneuvelen die, dan mist hij echte voedingen en —
        // erger — vuren de uitsluitingen niet meer op "kabels" en "adapters".
        ("twee voedingen te koop", "voeding", true),
        ("psu kabels set", "kabel", true),
        ("originele adapters", "adapter", true),
        ("losse snoeren", "snoer", true),
        ("voedingskabel 8-pins", "voeding", false),
    ];
    for (title, pattern, expected) in letters_need_boundaries {
        if pattern_occurs(title, pattern) != expected {
            return Err(format!(
                "\"{pattern}\" in \"{title}\" hoorde {expected} te geven"
            ));
        }
    }

    let digits_stay_substrings = [
        ("rtx3090ti 24gb", "3090 ti", false),
        ("rtx3090ti 24gb", "3090ti", true),
        ("rtx4090 gaming", "4090", true),
        ("msi 3090 ti suprim", "3090 ti", true),
    ];
    for (title, pattern, expected) in digits_stay_substrings {
        if pattern_occurs(title, pattern) != expected {
            return Err(format!(
                "\"{pattern}\" in \"{title}\" hoorde {expected} te geven"
            ));
        }
    }
    Ok(())
}

fn check_schema_survives_reopening(_settings: &Settings) -> Result<(), String> {
    let directory = scratch_directory("schema")?;
    let path = directory.join("kaartenjager.db");

    let first = Database::open(&path)?;
    if !first.freshly_created {
        return Err("een lege map hoort een nieuw schema op te leveren".into());
    }
    store(&first, &sample_finding("1", 1200.0, 33.0), 1_000)?;
    drop(first);

    let again = Database::open(&path)?;
    if again.freshly_created {
        return Err("een bestaande database hoort niet opnieuw aangemaakt te worden".into());
    }
    if again.count("finding") != 1 {
        return Err("de vondst uit de eerste sessie is verdwenen".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

fn check_price_history_only_on_change(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("prijzen")?;

    store(&database, &sample_finding("2", 1200.0, 33.0), 1_000)?;
    store(&database, &sample_finding("2", 1200.0, 33.0), 2_000)?;
    if database.count("sighting") != 1 {
        return Err("dezelfde prijs tweemaal hoort één regel te geven".into());
    }

    store(&database, &sample_finding("2", 1100.0, 39.0), 3_000)?;
    if database.count("sighting") != 2 {
        return Err("een andere prijs hoort een tweede regel te geven".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

/// Een INSERT OR REPLACE per ronde zou `pushed_at` wissen, en dan meldt Discord dezelfde
/// vondst vijftien keer per dag.
fn check_one_time_fields_survive(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("eenmalig")?;
    let finding = sample_finding("3", 1200.0, 33.0);

    store(&database, &finding, 1_000)?;
    database.mark_pushed("vinted:3", 1200.0, 1_000)?;

    // Vier rondes later, zelfde advertentie, zelfde prijs.
    for round in 1..=4 {
        store(&database, &finding, 1_000 + round * 3_600)?;
    }

    let again = database.findings_to_push()?;
    if !again.is_empty() {
        return Err("een al gemelde vondst hoort stil te blijven".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

/// De prijs gaat omhoog: geen vondst meer. Komt hij later terug zonder dat de prijs zakte,
/// dan is dat de drempel die bewoog en geen nieuws.
fn check_leaving_and_returning(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("verlaten")?;

    store(&database, &sample_finding("4", 1200.0, 33.0), 1_000)?;
    if !database.clear_finding("vinted:4", 1900.0, 2_000)? {
        return Err("een te dure advertentie hoort still_a_find op 0 te zetten".into());
    }
    if database.clear_finding("vinted:4", 1900.0, 3_000)? {
        return Err("tweemaal wegstrepen hoort maar één keer te tellen".into());
    }

    // Terug tegen dezelfde prijs als waarop hij eruit liep: de tabel bewoog, niet de markt.
    store(&database, &sample_finding("4", 1900.0, 5.0), 4_000)?;
    let became = database.became_a_find_at("vinted:4")?;
    if became != 1_000 {
        return Err(format!(
            "zonder prijsdaling hoort became_a_find_at op 1000 te blijven, stond op {became}"
        ));
    }

    // Nu wél goedkoper dan toen hij eruit liep: echt nieuws.
    database.clear_finding("vinted:4", 1900.0, 5_000)?;
    store(&database, &sample_finding("4", 1400.0, 22.0), 6_000)?;
    let became = database.became_a_find_at("vinted:4")?;
    if became != 6_000 {
        return Err(format!(
            "een echte prijsdaling hoort became_a_find_at te vernieuwen, stond op {became}"
        ));
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

fn check_gone_needs_two_checks(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("verdwenen")?;
    store(&database, &sample_finding("5", 1200.0, 33.0), 1_000)?;

    if database.note_gone("vinted:5", false, 2_000)? {
        return Err("één keer niet gevonden hoort nog niet verdwenen te zijn".into());
    }
    if !database.note_gone("vinted:5", false, 3_000)? {
        return Err("twee keer op rij hoort wel verdwenen te zijn".into());
    }

    // Toch weer teruggezien: dan bestaat hij nog.
    store(&database, &sample_finding("5", 1200.0, 33.0), 4_000)?;
    if database.due_for_recheck(10, 0)?.is_empty() {
        return Err("een teruggeziene advertentie hoort weer meegecontroleerd te worden".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

fn check_push_threshold(settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("drempel")?;

    let mut deal = sample_finding("6", 1260.0, 30.0);
    deal.level = crate::listing::Level::Deal;
    store(&database, &deal, 1_000)?;
    if !crate::hunt::decide_pushes(&database, settings, 1_000)?.is_empty() {
        return Err("30% onder de markt hoort bij een grens van 35% stil te blijven".into());
    }

    store(&database, &sample_finding("7", 1080.0, 40.0), 1_000)?;
    let pushes = crate::hunt::decide_pushes(&database, settings, 1_000)?;
    if pushes.len() != 1 || pushes[0].key != "vinted:7" {
        return Err("40% onder de markt hoorde wel gemeld te worden".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

fn check_push_once(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("melden")?;

    store(&database, &sample_finding("8", 1080.0, 40.0), 1_000)?;
    if database.findings_to_push()?.len() != 1 {
        return Err("de eerste melding hoort te gaan".into());
    }
    database.mark_pushed("vinted:8", 1080.0, 1_000)?;

    if !database.findings_to_push()?.is_empty() {
        return Err("dezelfde advertentie hoort geen tweede bericht te geven".into());
    }

    // Vijf procent lager is nog geen nieuws.
    store(&database, &sample_finding("8", 1026.0, 43.0), 2_000)?;
    if !database.findings_to_push()?.is_empty() {
        return Err("vijf procent lager hoort nog stil te blijven".into());
    }

    // Tien procent lager wel.
    store(&database, &sample_finding("8", 972.0, 46.0), 3_000)?;
    if database.findings_to_push()?.len() != 1 {
        return Err("tien procent lager hoort een tweede bericht te geven".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

fn check_one_open_request(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("wachtrij")?;
    store(&database, &sample_finding("9", 1200.0, 33.0), 1_000)?;

    let first = database.request_review("vinted:9", 1_000)?;
    let second = database.request_review("vinted:9", 1_010)?;
    if first != second {
        return Err("tweemaal drukken hoort hetzelfde verzoek op te leveren".into());
    }
    if database.open_reviews()?.len() != 1 {
        return Err("er hoort één verzoek open te staan, geen twee".into());
    }

    let taken = database.take_reviews(1_020)?;
    if taken.len() != 1 || taken[0].attempts != 0 {
        return Err("oppakken hoort het openstaande verzoek terug te geven".into());
    }
    database.answer_review(first, "ziet er echt uit", "kijken", 1_030)?;
    if !database.open_reviews()?.is_empty() {
        return Err("een beantwoord verzoek hoort niet meer open te staan".into());
    }

    // Beantwoord: dan mag er een nieuw verzoek voor dezelfde advertentie komen.
    let third = database.request_review("vinted:9", 1_040)?;
    if third == first {
        return Err("na een antwoord hoort er een nieuw verzoek te ontstaan".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

/// Een verzoek dat opgepakt wordt maar nooit beantwoord blijft anders eeuwig terugkomen, en
/// elke terugkeer kost een agent-beurt.
fn check_review_attempts(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("pogingen")?;
    store(&database, &sample_finding("10", 1200.0, 33.0), 1_000)?;
    database.request_review("vinted:10", 1_000)?;

    let mut clock = 2_000;
    for poging in 1..=3 {
        let taken = database.take_reviews(clock)?;
        if taken.len() != 1 {
            return Err(format!("poging {poging} hoorde het verzoek terug te geven"));
        }
        // Een uur verder zonder antwoord: het verzoek komt vanzelf terug in de wachtrij.
        clock += crate::db::STALE_AFTER_SECONDS + 1;
    }

    let taken = database.take_reviews(clock)?;
    if !taken.is_empty() {
        return Err("na drie pogingen hoort het verzoek als mislukt afgesloten te zijn".into());
    }
    if !database.open_reviews()?.is_empty() {
        return Err("een mislukt verzoek hoort niet meer open te staan".into());
    }

    // Mislukt is een eindtoestand, dus de knop werkt weer.
    database.request_review("vinted:10", clock + 10)?;
    if database.open_reviews()?.len() != 1 {
        return Err("na een mislukking hoort een nieuw verzoek te kunnen".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

/// Zonder de stempels zou alles wat overkomt als "nieuw" gelden en zou Discord tweehonderd
/// oude bekenden opnieuw melden.
fn check_migration_is_quiet(_settings: &Settings) -> Result<(), String> {
    let directory = scratch_directory("overgang")?;
    let finding = sample_finding("11", 1080.0, 40.0);
    let line = serde_json::to_string(&finding).map_err(|error| error.to_string())?;
    std::fs::write(directory.join("recent.jsonl"), format!("{line}\n"))
        .map_err(|error| error.to_string())?;
    // Een halve regel mag de rest niet kosten.
    std::fs::write(directory.join("queue.jsonl"), "{ kapot\n")
        .map_err(|error| error.to_string())?;

    let database = Database::open(&directory.join("kaartenjager.db"))?;
    let outcome = migrate::from_files(&database, &directory, 9_000)?;
    if outcome.findings != 1 {
        return Err(format!("er hoorde één vondst over te komen, het waren er {}", outcome.findings));
    }
    if !database.findings_to_push()?.is_empty() {
        return Err("een overgezette vondst hoort niet opnieuw naar Discord te gaan".into());
    }
    if database.state("last_visit").as_deref() != Some("9000") {
        return Err("de overgang hoort het laatste bezoek te stempelen, anders is alles nieuw".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}


/// De hercontrole leunt op het schema.org-blok dat beide bronnen in hun advertentiepagina
/// zetten. Een verkochte advertentie telt als verdwenen: kopen kun je hem toch niet meer.
fn check_recheck_parsing(_settings: &Settings) -> Result<(), String> {
    let page = |body: &str| {
        format!(r#"<html><head><script type="application/ld+json">{body}</script></head></html>"#)
    };

    let for_sale = page(
        r#"{"@type":"Product","name":"RTX 4090","description":"Nette kaart",
            "offers":{"@type":"Offer","price":1260.70,"priceCurrency":"EUR",
                      "availability":"https://schema.org/InStock"}}"#,
    );
    match crate::detail::read_page(&for_sale) {
        crate::detail::PageState::Present {
            price_euros: Some(price),
            description,
        } => {
            if (price - 1260.70).abs() > 0.01 {
                return Err(format!("prijs werd {price} in plaats van 1260,70"));
            }
            if description.as_deref() != Some("Nette kaart") {
                return Err("de beschrijving werd niet meegelezen".into());
            }
        }
        _ => return Err("een advertentie die te koop staat hoort een prijs op te leveren".into()),
    }

    // Een prijs als tekst, met een komma, komt ook voor.
    let as_text = page(
        r#"{"@type":"Product","offers":[{"@type":"Offer","price":"945,70"}]}"#,
    );
    match crate::detail::read_page(&as_text) {
        crate::detail::PageState::Present {
            price_euros: Some(price),
            ..
        } if (price - 945.70).abs() < 0.01 => {}
        _ => return Err("een prijs als tekst met komma hoorde gelezen te worden".into()),
    }

    let sold = page(
        r#"{"@type":"Product","offers":{"@type":"Offer","price":1260.70,
            "availability":"https://schema.org/SoldOut"}}"#,
    );
    match crate::detail::read_page(&sold) {
        // Verkocht is iets anders dan verwijderd, en dat verschil hoort bewaard te blijven:
        // binnen het uur verkocht is een koopje dat iemand anders zag.
        crate::detail::PageState::Gone { sold: true } => {}
        crate::detail::PageState::Gone { sold: false } => {
            return Err("een verkochte advertentie hoorde als verkocht te tellen, niet als verwijderd".into())
        }
        _ => return Err("een verkochte advertentie hoort als verdwenen te tellen".into()),
    }

    // Een pagina zonder blok is niet "bestaat nog": op Vinted is dat juist hoe een verkochte
    // advertentie eruitziet. Gemeten op 26 augustus 2026: levende advertenties leveren het
    // blok met InStock, een verkochte levert een pagina van bijna twee megabyte zonder blok.
    // De ronde beslist wat ermee gebeurt, want één onleesbare pagina is iets anders dan
    // allemaal tegelijk.
    if !matches!(
        crate::detail::read_page("<html><body>iets anders</body></html>"),
        crate::detail::PageState::Unreadable
    ) {
        return Err("een pagina zonder blok hoort als onleesbaar te tellen, niet als aanwezig".into());
    }

    Ok(())
}


/// Het schema.org-blok uit een echte advertentiepagina, opgehaald op 25 augustus 2026.
/// Beide bronnen schrijven de prijs anders op: Vinted als getal, Marktplaats als tekst.
fn check_recheck_vinted_page(_settings: &Settings) -> Result<(), String> {
    match crate::detail::read_page(VINTED_ITEM_PAGE) {
        crate::detail::PageState::Present {
            price_euros: Some(price),
            description,
        } => {
            if (price - 450.0).abs() > 0.01 {
                return Err(format!("prijs werd {price} in plaats van 450"));
            }
            if description.is_none() {
                return Err("de beschrijving hoorde meegelezen te worden".into());
            }
            Ok(())
        }
        _ => Err("de Vinted-pagina hoorde een prijs op te leveren".into()),
    }
}

/// Op Marktplaats is het Product-blok niet het eerste: er staat een BreadcrumbList voor.
/// Dat is precies waar de lus overheen moet lopen.
fn check_recheck_marktplaats_page(_settings: &Settings) -> Result<(), String> {
    match crate::detail::read_page(MARKTPLAATS_ITEM_PAGE) {
        crate::detail::PageState::Present {
            price_euros: Some(price),
            ..
        } => {
            if (price - 1199.0).abs() > 0.01 {
                return Err(format!("prijs werd {price} in plaats van 1199"));
            }
            Ok(())
        }
        _ => Err("de Marktplaats-pagina hoorde een prijs op te leveren".into()),
    }
}


/// Vier regels: wat, hoeveel onder, welke uitvoering, waar. De rest staat in de app, en dat
/// was het hele punt van de verhuizing weg van Discord.
fn check_push_message(settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("bericht")?;

    let mut finding = sample_finding("12", 620.0, 38.0);
    finding.matched_as = "RTX 3090".to_string();
    finding.listing.title = "RTX 3090 Founders Edition".to_string();
    finding.listing.delivery = Delivery::PickupOnly;
    store(&database, &finding, 1_000)?;

    let pushes = database.findings_to_push()?;
    if pushes.len() != 1 {
        return Err("38% onder de markt hoorde gemeld te worden".into());
    }

    let message = crate::report::render_round(&pushes, 0, settings);
    let lines: Vec<&str> = message.trim_end().lines().collect();
    if lines.len() != 5 {
        return Err(format!("het bericht heeft {} regels in plaats van 5:\n{message}", lines.len()));
    }
    if lines[0] != "topvondst" {
        return Err(format!("regel 1 hoort te zeggen wat voor vondst het is: {}", lines[0]));
    }
    if !lines[1].contains("RTX 3090") || !lines[1].contains("620") {
        return Err(format!("regel 2 hoort het model en de prijs te noemen: {}", lines[1]));
    }
    // Het marktbereik komt uit de tabel, niet uit de database.
    if !lines[2].contains("38% onder de markt") || !lines[2].contains("750") {
        return Err(format!("regel 3 hoort het percentage en het marktbereik te noemen: {}", lines[2]));
    }
    if !lines[3].contains("alleen ophalen") || !lines[3].contains("Vinted") {
        return Err(format!("regel 4 hoort de uitvoering en de bron te noemen: {}", lines[3]));
    }
    if !lines[4].starts_with("https://") {
        return Err(format!("regel 5 hoort de link te zijn: {}", lines[4]));
    }

    let with_queue = crate::report::render_round(&pushes, 2, settings);
    if !with_queue.contains("2 advertenties wachten al even op een handmatige beoordeling.")
        || !with_queue.contains("kaartenjager reviews pending")
    {
        return Err("een oudere wachtrij hoort te wijzen op handmatige afhandeling".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}


/// Een advertentie die gereserveerd raakt is niet meer te koop. De zeef weert hem, en zonder
/// een schrijfactie zou hij daardoor juist eeuwig als levende vondst blijven staan: de
/// beoordeling ziet hem niet meer, en de hercontrole slaat hem over omdat hij deze ronde
/// wél in de resultaten stond.
fn check_reserved_clears_finding(settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("gereserveerd")?;
    store(&database, &sample_finding("13", 1080.0, 40.0), 1_000)?;

    let mut reserved = sample_listing("13", 1080.0);
    reserved.reserved = true;
    let sieve = Sieve::new(&settings.filters);
    if sieve.check(&reserved).is_ok() {
        return Err("een gereserveerde advertentie hoort geweerd te worden".into());
    }

    // Wat de ronde met een geweerde advertentie doet.
    database.clear_finding("vinted:13", reserved.price_euros, 2_000)?;
    if !database.findings_to_push()?.is_empty() {
        return Err("een gereserveerde advertentie hoort niet meer gemeld te worden".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}


/// Twee wekberichten kort na elkaar, of een handmatige `reviews take` ernaast: zonder deze
/// regel krijgt de tweede aanroep hetzelfde verzoek opnieuw, en is de pogingengrens binnen
/// een seconde op.
fn check_take_skips_in_flight(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("dubbel-oppakken")?;
    store(&database, &sample_finding("14", 1200.0, 33.0), 1_000)?;
    database.request_review("vinted:14", 1_000)?;

    if database.take_reviews(1_010)?.len() != 1 {
        return Err("het eerste oppakken hoort het verzoek te geven".into());
    }
    if !database.take_reviews(1_020)?.is_empty() {
        return Err("een tweede aanroep hoort niets te geven zolang het eerste nog loopt".into());
    }
    // Maar `pending` toont hem wel: hij staat immers nog open.
    if database.open_reviews()?.len() != 1 {
        return Err("een opgepakt verzoek hoort nog wel open te staan".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

/// De overgang is te herhalen. Dan mag hij niet alsnog wegstrepen wat je nog niet gezien hebt.
fn check_migration_repeats_safely(_settings: &Settings) -> Result<(), String> {
    let directory = scratch_directory("overgang-herhaald")?;
    let finding = sample_finding("15", 1080.0, 40.0);
    let line = serde_json::to_string(&finding).map_err(|error| error.to_string())?;
    std::fs::write(directory.join("recent.jsonl"), format!("{line}\nkapotte regel\n"))
        .map_err(|error| error.to_string())?;

    let database = Database::open(&directory.join("kaartenjager.db"))?;
    let first = migrate::from_files(&database, &directory, 9_000)?;
    if first.skipped != 1 {
        return Err(format!(
            "een onleesbare regel hoort geteld te worden, skipped stond op {}",
            first.skipped
        ));
    }

    // Doe alsof de app sindsdien een bezoek heeft vastgelegd.
    database.set_state("last_visit", "12345")?;
    migrate::from_files(&database, &directory, 20_000)?;
    if database.state("last_visit").as_deref() != Some("12345") {
        return Err("een herhaalde overgang hoort het laatste bezoek met rust te laten".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}


/// De hoogste kortingspercentages zijn vrijwel altijd oplichting: een kaart op een kwart van
/// de marktprijs is per definitie de luidste melding van de dag. Zonder deze zeef bestaat het
/// Discord-kanaal vooral uit nepadvertenties.
fn check_below_floor_stays_quiet(settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("bodem")?;

    // De testtabel zet de bodem van de 3090 Ti op €550 en de markt op €950.
    let mut oplichterij = sample_finding("16", 300.0, 68.0);
    oplichterij.matched_as = "RTX 3090 Ti".to_string();
    store(&database, &oplichterij, 1_000)?;

    let pushes = crate::hunt::decide_pushes(&database, settings, 1_000)?;
    if !pushes.is_empty() {
        return Err(format!(
            "een vondst onder de bodem hoorde niet gemeld te worden, er gingen er {} uit",
            pushes.len()
        ));
    }

    // Wel gestempeld, anders komt hij elke ronde opnieuw langs en duwt één prijsstijging hem
    // alsnog het kanaal in.
    if !database.findings_to_push()?.is_empty() {
        return Err("een gefilterde vondst hoort toch zijn stempel te krijgen".into());
    }

    // En een geloofwaardige vondst gaat wél door: boven de bodem, ruim onder de markt.
    let mut echt = sample_finding("17", 600.0, 36.8);
    echt.matched_as = "RTX 3090 Ti".to_string();
    store(&database, &echt, 2_000)?;
    let pushes = crate::hunt::decide_pushes(&database, settings, 2_000)?;
    if pushes.len() != 1 || pushes[0].key != "vinted:17" {
        return Err("een geloofwaardige vondst boven de bodem hoorde wel gemeld te worden".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}


/// Zonder oude bestanden valt er niets weg te strepen. Stempelen zou hier averechts werken:
/// de overgang draait vlak vóór de eerste ronde, dus alles wat die ronde vindt krijgt
/// hetzelfde tijdstempel en zou meteen als "al gezien" gelden — een lege eerste inbox.
fn check_fresh_install_keeps_first_round(_settings: &Settings) -> Result<(), String> {
    let directory = scratch_directory("verse-installatie")?;
    let database = Database::open(&directory.join("kaartenjager.db"))?;

    let outcome = migrate::from_files(&database, &directory, 9_000)?;
    if outcome.findings != 0 {
        return Err("er stonden geen oude bestanden, dus er hoorde niets over te komen".into());
    }
    if database.state("last_visit").is_some() {
        return Err("zonder overgezette vondsten hoort er geen bezoek gestempeld te worden".into());
    }
    // De markering zelf wél, anders probeert elke ronde het opnieuw.
    if database.state("migrated_from_files_at").is_none() {
        return Err("de overgang hoort zichzelf wel af te vinken".into());
    }

    // En dan telt de eerste vondst gewoon als nieuw.
    store(&database, &sample_finding("18", 1200.0, 33.0), 9_000)?;
    let visited: i64 = database.state("last_visit").map_or(0, |value| value.parse().unwrap_or(0));
    if database.became_a_find_at("vinted:18")? <= visited {
        return Err("de eerste vondst van een verse installatie hoort nieuw te zijn".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}


/// De database die al draait staat op schema 1. Die moet meekunnen zonder dat er iets
/// verloren gaat — anders is bijwerken hetzelfde als opnieuw beginnen.
fn check_migration_to_schema_two(_settings: &Settings) -> Result<(), String> {
    let directory = scratch_directory("migratie-2")?;
    let path = directory.join("kaartenjager.db");

    // Een database zoals versie 1 hem achterliet: prijzen in price_point, geen sighting.
    let oud = rusqlite::Connection::open(&path).map_err(|error| error.to_string())?;
    oud.execute_batch(&format!(
        "{SCHEMA_ONE}{}",
        r#"
        INSERT INTO listing (key, source, listing_id, title, url, first_seen, last_seen)
          VALUES ('vinted:20', 'vinted', '20', 'oude kaart', 'https://x', 100, 200);
        INSERT INTO price_point (key, seen_at, price_cents, asking_cents)
          VALUES ('vinted:20', 100, 50000, 50000), ('vinted:20', 200, 45000, 45000);
        "#
    ))
    .map_err(|error| error.to_string())?;
    drop(oud);

    let database = Database::open(&path)?;
    if database.count("sighting") != 2 {
        return Err("de prijsgeschiedenis is niet meegekomen naar sighting".into());
    }
    if database.listing("vinted:20").is_none() {
        return Err("de advertentie is de migratie niet doorgekomen".into());
    }
    // Nog een keer openen mag niets opnieuw proberen.
    drop(database);
    let opnieuw = Database::open(&path)?;
    if opnieuw.count("sighting") != 2 {
        return Err("tweemaal openen na de migratie ging mis".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

/// Wat de cataloguspagina wél en niet levert, vastgezet.
///
/// De oude JSON-API gaf een plaatsingstijd (uit de fotostempel), een kijkersteller en een
/// zichtbaarheidsvlag. Die staan alle drie niet op de cataloguspagina. Dat is geen ramp — niets in
/// Rust leest `posted_at`, de hercontrole sorteert op `became_a_find_at`; `view_count` stond in
/// zoekresultaten altijd al op nul; en gereserveerd komt bij de eerstvolgende hercontrole alsnog
/// boven water. Maar het moet vaststaan, want als er ooit weer iets binnenkomt hoort dat op te
/// vallen in plaats van stilletjes te gebeuren.
fn check_vinted_catalog_velden(_settings: &Settings) -> Result<(), String> {
    let (listings, _) = vinted::parse_catalog(VINTED_CATALOG, "www.vinted.nl");
    let eerste = listings.first().ok_or("geen advertenties in het testbestand")?;

    if eerste.listing_id != "9903695264" {
        return Err(format!("eerste advertentie is {}", eerste.listing_id));
    }
    if eerste.title != "RTX 3090 (hs)" {
        return Err(format!("titel werd {:?}", eerste.title));
    }
    if eerste.condition != "Goed" {
        return Err(format!("staat werd {:?}", eerste.condition));
    }
    if (eerste.asking_price_euros - 450.0).abs() > 0.005 {
        return Err(format!("vraagprijs werd {}", eerste.asking_price_euros));
    }
    if (eerste.price_euros - 473.20).abs() > 0.005 {
        return Err(format!("totaalprijs werd {}", eerste.price_euros));
    }
    if eerste.url != "https://www.vinted.nl/items/9903695264-rtx-3090-hs" {
        return Err(format!("URL werd {:?}", eerste.url));
    }
    if eerste.favourite_count != Some(22) {
        return Err(format!("favorieten werden {:?}", eerste.favourite_count));
    }

    if eerste.posted_at.is_some() {
        return Err("de cataloguspagina geeft geen plaatsingstijd; hier stond er wel een".into());
    }
    if eerste.view_count.is_some() {
        return Err("de cataloguspagina geeft geen kijkersteller".into());
    }
    if eerste.reserved {
        return Err("het raster zegt niets over gereserveerd; standaard hoort false te zijn".into());
    }
    // Eén foto per rij in het raster zegt niets over hoeveel er zijn. Nul betekent onbekend, net
    // als bij Marktplaats. Eén zou de waarschuwing "maar één foto" onder élke Vinted-vondst
    // zetten, en die staat dan in Discord.
    if eerste.photo_count != 0 {
        return Err(format!("fototelling werd {}", eerste.photo_count));
    }

    // Zonder "Merk:" in de samenvatting staat de titel in `--description-title` en wordt de
    // ondertitel "maat - staat". Wie titel of staat uit die elementen haalt leest hier "Wandelshirt"
    // als merk en "L / 40 / 12 - Nieuw zonder prijskaartje" als staat.
    let zonder_merk = listings
        .iter()
        .find(|listing| listing.listing_id == "7881532373")
        .ok_or("de rij zonder merk staat niet in het testbestand")?;
    if zonder_merk.title != "Wandelshirt" {
        return Err(format!("titel zonder merk werd {:?}", zonder_merk.title));
    }
    if zonder_merk.condition != "Nieuw zonder prijskaartje" {
        return Err(format!("staat zonder merk werd {:?}", zonder_merk.condition));
    }

    // Een komma in de titel zelf, terwijl de samenvatting ook op komma's is opgebouwd.
    let met_komma = listings
        .iter()
        .find(|listing| listing.listing_id == "8036665284")
        .ok_or("de rij met een komma in de titel ontbreekt")?;
    if !met_komma.title.contains("( Waterblock seul, pas de gpu )") {
        return Err(format!("titel met komma werd {:?}", met_komma.title));
    }

    // &amp; hoort als & terug te komen, anders zoekt de prijstabel naar het verkeerde woord.
    let met_entiteit = listings
        .iter()
        .find(|listing| listing.listing_id == "9659182431")
        .ok_or("de rij met een HTML-entiteit ontbreekt")?;
    if !met_entiteit.title.contains("5090 &") {
        return Err(format!("titel met entiteit werd {:?}", met_entiteit.title));
    }
    if (met_entiteit.price_euros - 3045.70).abs() > 0.005 {
        return Err(format!("prijs van vier cijfers werd {}", met_entiteit.price_euros));
    }

    Ok(())
}

/// Bij een echt koopje lopen de tellers binnen minuten op. Dat is de enige maat voor
/// belangstelling die we hebben, dus een verandering daarin hoort een regel op te leveren —
/// ook als de prijs gelijk blijft.
fn check_interest_is_recorded(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("belangstelling")?;

    let mut finding = sample_finding("21", 620.0, 38.0);
    finding.listing.view_count = Some(3);
    finding.listing.favourite_count = Some(0);
    store(&database, &finding, 1_000)?;

    // Zelfde prijs, zelfde belangstelling: niets nieuws.
    store(&database, &finding, 2_000)?;
    if database.count("sighting") != 1 {
        return Err("niets veranderd hoort geen tweede regel te geven".into());
    }

    // Zelfde prijs, meer kijkers: dat is wél nieuws.
    finding.listing.view_count = Some(41);
    finding.listing.favourite_count = Some(6);
    store(&database, &finding, 3_000)?;
    if database.count("sighting") != 2 {
        return Err("oplopende belangstelling hoorde vastgelegd te worden".into());
    }

    // Een hercontrole levert geen tellers op; die mag geen lege regel schrijven.
    database.record_price("vinted:21", 620.0, 620.0, 4_000)?;
    if database.count("sighting") != 2 {
        return Err("een hercontrole zonder tellers hoorde niets toe te voegen".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

/// Bij rondes van vijf minuten kan een trage ronde de volgende inhalen. Twee tegelijk
/// verdubbelen alleen het aantal verzoeken aan Vinted en Marktplaats.
fn check_round_lock(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("slot")?;

    if !database.take_round_lock(1_000, 900)? {
        return Err("het eerste slot hoorde te lukken".into());
    }
    if database.take_round_lock(1_100, 900)? {
        return Err("een tweede ronde hoorde niet te mogen starten".into());
    }

    database.release_round_lock()?;
    if !database.take_round_lock(1_200, 900)? {
        return Err("na loslaten hoorde het weer te mogen".into());
    }

    // Een ronde die omviel laat het slot staan. Dat mag de wachter niet voorgoed stilzetten.
    if !database.take_round_lock(1_200 + 901, 900)? {
        return Err("een vastgelopen slot hoort vanzelf te vervallen".into());
    }

    // En een stempel uit de toekomst, van een klok die terugliep, mag hem al helemaal niet
    // voorgoed stilzetten — dat is precies een storing die je nooit ziet aankomen.
    database.set_state("round_running_since", "999999999999")?;
    if !database.take_round_lock(2_000, 900)? {
        return Err("een slot uit de toekomst hoort te vervallen, niet eeuwig te blokkeren".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}


/// Bij rondes van vijf minuten zou een wachtrij die blijft staan elke ronde hetzelfde bericht
/// naar Discord sturen. Dat is precies de ruis waar dit ontwerp vanaf moest.
fn check_nag_does_not_repeat(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("vangnet")?;
    store(&database, &sample_finding("22", 1200.0, 33.0), 1_000)?;
    database.request_review("vinted:22", 1_000)?;

    // Meteen na het verzoek is er nog niets te melden.
    if database.reviews_waiting_longer_than(900, 1_100)? != 0 {
        return Err("een vers verzoek hoort nog niet gemeld te worden".into());
    }
    // Een kwartier later wel.
    if database.reviews_waiting_longer_than(900, 2_000)? != 1 {
        return Err("een verzoek dat een kwartier wacht hoort gemeld te worden".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}


/// Een verkochte Vinted-advertentie geeft HTTP 200 zonder schema.org-blok. Wie dat als
/// "bestaat nog" leest, houdt hem eeuwig als levende vondst in de inbox — en dat is precies
/// de advertentie waarvan je wilde weten hoe snel hij wegging.
fn check_sold_vinted_page(_settings: &Settings) -> Result<(), String> {
    if !matches!(
        crate::detail::read_page(VINTED_ITEM_SOLD),
        crate::detail::PageState::Unreadable
    ) {
        return Err("een verkochte pagina hoort onleesbaar te heten, niet aanwezig".into());
    }
    // En de val: "Verkocht" staat wél in de pagina, maar alleen in de taalbestanden.
    if !VINTED_ITEM_SOLD.contains("Verkocht") {
        return Err("het testbestand mist juist het woord waarop je niet moet toetsen".into());
    }
    Ok(())
}


/// Vinted blokkeerde de server nadat de scan naar elke vijf minuten ging. Elke ronde daarna
/// dertien zoekopdrachten tegen een dichte deur gooien is precies hoe je een korte rem in een
/// lange blokkade verandert.
fn check_source_backoff(_settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("blokkade")?;

    if database.source_blocked_until("vinted") != 0 {
        return Err("een onbekende bron hoort niet geblokkeerd te heten".into());
    }

    // Eerste keer: een kwartier rust.
    let wait = database.note_source_blocked("vinted", 10_000)?;
    if wait != 900 {
        return Err(format!("de eerste rustperiode werd {wait} seconden, verwacht 900"));
    }
    if database.source_blocked_until("vinted") != 10_900 {
        return Err("de rustperiode staat niet op het juiste moment".into());
    }

    // Hielp niet: dan verdubbelen, want opnieuw hetzelfde proberen is dieper graven.
    if database.note_source_blocked("vinted", 20_000)? != 1_800 {
        return Err("een tweede blokkade hoort de rustperiode te verdubbelen".into());
    }
    if database.source_strikes("vinted") != 2 {
        return Err("de teller loopt niet mee".into());
    }

    // En de andere bron blijft er los van staan.
    if database.source_blocked_until("marktplaats") != 0 {
        return Err("een blokkade bij de ene bron mag de andere niet raken".into());
    }

    // Een geslaagde ronde zet alles terug.
    database.note_source_healthy("vinted")?;
    if database.source_blocked_until("vinted") != 0 || database.source_strikes("vinted") != 0 {
        return Err("na een geslaagde ronde hoort de blokkade vergeten te zijn".into());
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}


/// Een inbox vol oude vondsten is grotendeels verkocht, en die horen gemarkeerd te worden.
/// Maar als de bron zijn opmaak verandert lijkt álles verkocht, en dat zou de inbox
/// onherstelbaar leegvegen — wat verdwenen heet wordt immers niet meer gecontroleerd.
fn check_unreadable_verdict(_settings: &Settings) -> Result<(), String> {
    use crate::hunt::source_markup_looks_broken;

    // Gemengd: de lezer werkt, dus onleesbaar betekent verkocht. Ook als het er veel zijn.
    for (leesbaar, onleesbaar) in [(1usize, 1usize), (1, 29), (5, 25), (10, 0)] {
        if source_markup_looks_broken(leesbaar, onleesbaar) {
            return Err(format!(
                "{onleesbaar} onleesbaar naast {leesbaar} leesbaar hoort gewoon verkocht te heten"
            ));
        }
    }

    // Niets leesbaar: dan valt het onderscheid niet te maken en doen we niets.
    for (leesbaar, onleesbaar) in [(0usize, 1usize), (0, 30)] {
        if !source_markup_looks_broken(leesbaar, onleesbaar) {
            return Err(format!(
                "{onleesbaar} onleesbaar zonder één leesbare pagina hoort verdacht te heten"
            ));
        }
    }

    // Niets onleesbaar is nooit verdacht.
    if source_markup_looks_broken(0, 0) {
        return Err("een ronde zonder onleesbare pagina's hoort niet verdacht te heten".into());
    }
    Ok(())
}


/// De meldgrens is een percentage onder de markt, de oplichtingsbodem een vast bedrag.
/// Kruisen die elkaar, dan is elke advertentie die de meldgrens haalt al als oplichterij
/// weggezet en blijft het kanaal stil — een fout die je pas na weken opvalt.
fn check_silent_rule_is_reported(settings: &Settings) -> Result<(), String> {
    // De testtabel: 3090 Ti met markt 950 en bodem 550. Bij 35% is de grens 617,50, dus die
    // regel kan melden.
    let mut settings = settings.clone();
    settings.notify.push_below_market_percent = 35.0;
    if !settings.cards_that_can_never_notify().is_empty() {
        return Err("bij 35% hoort geen enkele regel stil te staan in deze tabel".into());
    }

    // Bij 45% zakt de grens naar 522,50 en komt hij onder de bodem van 550 te liggen.
    settings.notify.push_below_market_percent = 45.0;
    let stil = settings.cards_that_can_never_notify();
    if !stil.iter().any(|(naam, _, _)| *naam == "RTX 3090 Ti") {
        return Err("bij 45% hoort de 3090 Ti als stille regel gemeld te worden".into());
    }
    Ok(())
}


/// Een 403 moet als `Blocked` bij de aanroeper aankomen, langs élke weg: de sessie-aanvraag,
/// het zoeken, de hercontrole en het ophalen van een beschrijving.
///
/// Dit is geen theoretische zorg. Tweemaal is precies hier een fout ingeslopen: een
/// `map_err` die `Blocked` platsloeg tot een gewone fout, waardoor de terugvalregeling niet
/// vuurde en de ronde vrolijk dertien zoektermen en dertig hercontroles tegen een dichte deur
/// bleef gooien. Een luisteraar op localhost die niets anders doet dan 403 teruggeven vangt
/// dat, zonder ook maar één keer het echte internet aan te raken.
fn check_blocked_survives_every_path(_settings: &Settings) -> Result<(), String> {
    use crate::detail;
    use crate::http::{Failure, HttpClient};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();

    // Losgelaten, niet afgewacht: hoeveel verbindingen de cliënt precies maakt hangt af van
    // hergebruik, en wachten op een aantal dat nooit komt zou de zelftest laten hangen.
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut weg = [0u8; 1024];
            let _ = stream.read(&mut weg);
            let _ = stream.write_all(
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });

    let domain = format!("http://127.0.0.1:{port}");
    let mut client = HttpClient::new(0);

    // 1. Zoeken staat niet meer in deze lijst. Dat loopt sinds 2.0 langs een browser, en die
    //    laat zich niet aan een TcpListener hangen zonder dat er een Chromium moet draaien —
    //    en deze zelftest is ook de installatiepoort in install.sh, dus die mag dat niet eisen.
    //    Het oordeel zelf is een pure functie geworden en staat in
    //    `check_blocked_page_is_blocked` hieronder, met een echte 403 erin.

    let advertentie = Listing {
        source: "vinted".to_string(),
        listing_id: "1".to_string(),
        url: format!("{domain}/items/1"),
        ..Listing::default()
    };

    // 2. De hercontrole.
    match detail::recheck(&advertentie, &mut client) {
        Err(Failure::Blocked(_)) => {}
        Err(other) => return Err(format!("hercontrole gaf {other} in plaats van tegengehouden")),
        Ok(_) => return Err("een 403 hoort geen uitspraak over de advertentie te zijn".into()),
    }

    // 3. Het ophalen van een beschrijving.
    let mut kopie = advertentie.clone();
    match detail::enrich(&mut kopie, &mut client) {
        Err(Failure::Blocked(_)) => {}
        Err(other) => return Err(format!("beschrijving gaf {other} in plaats van tegengehouden")),
        Ok(()) => return Err("een 403 hoort geen beschrijving op te leveren".into()),
    }

    Ok(())
}


/// `check` stopt bij de eerste fout; `doctor` moet juist doorlopen. Het programma viel negen
/// uur stil zonder spoor, en dan wil je niet één regel zien maar alles wat eraan schort.
fn check_doctor_keeps_going(_settings: &Settings) -> Result<(), String> {
    let directory = scratch_directory("doctor")?;

    // Een configuratie die niet laadt, én geen database. Beide horen gemeld te worden.
    let config = directory.join("kapot.toml");
    std::fs::write(&config, "card_search_terms = [\"rtx 3090\"\n[notify]\n")
        .map_err(|error| error.to_string())?;

    // De database staat elders; doctor kijkt naar KAARTENJAGER_DB.
    unsafe { std::env::set_var("KAARTENJAGER_DB", directory.join("bestaat-niet.db")) };
    let rapport = crate::doctor::diagnose(Some(&config), 1_800_000_000);
    unsafe { std::env::remove_var("KAARTENJAGER_DB") };

    // Twee losse problemen: de configuratie én de database. Eén ervan melden en stoppen zou
    // betekenen dat je het tweede pas ontdekt nadat je het eerste hebt opgelost.
    if rapport.problems() < 2 {
        return Err(format!(
            "doctor meldde {} probleem(en), verwacht er minstens twee",
            rapport.problems()
        ));
    }

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}

/// Een 403 of 429 op de cataloguspagina hoort als tegengehouden binnen te komen, want dat is wat
/// de terugvaltrap laat lopen en de ronde bij Vinted laat stoppen.
///
/// Dit is de andere helft van `check_blocked_survives_every_path`. Tweemaal is precies hier een
/// fout ingeslopen — een `map_err` die `Blocked` platsloeg — waardoor de ronde vrolijk dertien
/// zoektermen lang tegen een dichte deur bleef gooien.
fn check_blocked_page_is_blocked(_settings: &Settings) -> Result<(), String> {
    use crate::sources::vinted::{classify, Outcome};

    match classify(VINTED_CATALOG, Some(403), Vec::new(), 0) {
        Outcome::HttpBlocked(403) => {}
        other => return Err(format!("403 werd {other:?}")),
    }
    match classify(VINTED_CATALOG, Some(429), Vec::new(), 0) {
        Outcome::HttpBlocked(429) => {}
        other => return Err(format!("429 werd {other:?}")),
    }
    Ok(())
}

/// Een controlepagina telt als tegengehouden: wachten helpt, doorgaan niet.
fn check_challenge_page_is_blocked(_settings: &Settings) -> Result<(), String> {
    use crate::sources::vinted::{classify, Outcome};

    match classify(VINTED_CATALOG_CHALLENGE, Some(200), Vec::new(), 0) {
        Outcome::Challenge(_) => Ok(()),
        other => Err(format!("de controlepagina werd {other:?}")),
    }
}

/// Het woord "datadome" staat zesmaal op een pagina waar niets aan de hand is: in
/// `DATADOME_CLIENT_SIDE_KEY`, in `web_datadome_script`, in `datadome_script_source` en in een
/// Nederlandse foutmelding in het woordenboek. Wie daarop zoekt om een blokkade te herkennen,
/// meldt élke geslaagde ronde als blokkade — en de terugvaltrap zet Vinted dan voorgoed stil.
///
/// Hetzelfde geldt voor `catalog.empty_state.title`: die staat in het woordenboek van elke pagina,
/// ook een pagina die volstaat met advertenties.
fn check_healthy_page_is_not_a_challenge(_settings: &Settings) -> Result<(), String> {
    use crate::sources::vinted::{classify, parse_catalog, Outcome};

    if !VINTED_CATALOG.contains("datadome_script_source") {
        return Err("het testbestand mist de echte datadome-regels; dan bewijst dit niets".into());
    }
    if !VINTED_CATALOG.contains("catalog.empty_state.title") {
        return Err("het testbestand mist de lege-staat-tekst; dan bewijst dit niets".into());
    }

    let (listings, rijen) = parse_catalog(VINTED_CATALOG, "www.vinted.nl");
    match classify(VINTED_CATALOG, Some(200), listings, rijen) {
        Outcome::Items(found) if found.len() == 6 => Ok(()),
        other => Err(format!("een gezonde pagina werd {other:?}")),
    }
}

/// Een verbouwing bij Vinted is geen blokkade. Het verschil is niet academisch: een blokkade zet
/// Vinted een kwartier tot twee uur stil en laat de trap oplopen, terwijl er niets te wachten valt
/// en er juist iemand naar moet kijken. Er hoort elke ronde een zichtbare probleemregel te komen.
fn check_changed_markup_is_not_a_block(_settings: &Settings) -> Result<(), String> {
    use crate::sources::vinted::{classify, parse_catalog, Outcome};

    let (listings, rijen) = parse_catalog(VINTED_CATALOG_CHANGED, "www.vinted.nl");
    if !listings.is_empty() {
        return Err("uit een verbouwde pagina kwamen advertenties, verwacht geen".into());
    }
    match classify(VINTED_CATALOG_CHANGED, Some(200), listings, rijen) {
        Outcome::Changed(_) => {}
        other => return Err(format!("een verbouwde pagina werd {other:?}")),
    }

    // En de halve verbouwing: rijen die er wel staan maar niet te lezen zijn.
    match classify(VINTED_CATALOG, Some(200), Vec::new(), 96) {
        Outcome::Changed(_) => Ok(()),
        other => Err(format!("96 onleesbare rijen werden {other:?}")),
    }
}

/// Een lege zoekopdracht is geen storing. Deze tak is zeldzaam — Vinted valt bij een zoekterm die
/// nergens op slaat terug op een willekeurige feed in plaats van op een lege pagina — maar hij moet
/// blijven staan: zonder hem zou elke lege pagina als verbouwing gelden, en dan is die melding
/// niets meer waard.
fn check_empty_search_is_not_a_problem(_settings: &Settings) -> Result<(), String> {
    use crate::sources::vinted::{classify, parse_catalog, Outcome};

    let (listings, rijen) = parse_catalog(VINTED_CATALOG_EMPTY, "www.vinted.nl");
    if rijen != 0 {
        return Err(format!("{rijen} rijen op een lege pagina"));
    }
    match classify(VINTED_CATALOG_EMPTY, Some(200), listings, rijen) {
        Outcome::NoResults => Ok(()),
        other => Err(format!("een lege pagina werd {other:?}")),
    }
}

/// Bedragen lezen. Vinted schrijft `€ 278,95` met een vaste spatie in de opmaak en `278.95 €` in de
/// samenvatting op dezelfde pagina. Eén verkeerd gelezen scheidingsteken maakt van duizend euro één
/// euro, en dat haalt élke drempel.
fn check_price_parsing(_settings: &Settings) -> Result<(), String> {
    use crate::sources::vinted::euros;

    let gevallen: [(&str, Option<f64>); 9] = [
        ("€\u{a0}265,00", Some(265.0)),
        ("€\u{a0}3780,70", Some(3780.70)),
        ("265.00 €", Some(265.0)),
        ("€ 1.234,50", Some(1234.50)),
        ("€ 1.250", Some(1250.0)),
        ("$1,250.00", Some(1250.0)),
        ("incl.", None),
        ("", None),
        ("€ 0,00", None),
    ];
    for (tekst, verwacht) in gevallen {
        let gelezen = euros(tekst);
        let klopt = match (gelezen, verwacht) {
            (Some(a), Some(b)) => (a - b).abs() < 0.005,
            (None, None) => true,
            _ => false,
        };
        if !klopt {
            return Err(format!("{tekst:?} werd {gelezen:?}, verwacht {verwacht:?}"));
        }
    }
    Ok(())
}

/// Verkoper en fototelling komen sinds 2.0 van de artikelpagina. De cataloguspagina noemt geen
/// verkoper, en toont één foto per rij wat over het werkelijke aantal niets zegt. Die pagina wordt
/// voor de beschrijving toch al opgehaald, dus het kost geen extra verzoek -- maar het moet wel
/// gelezen worden, anders staat er bij elke Vinted-vondst geen verkoper.
fn check_vinted_page_names_the_seller(_settings: &Settings) -> Result<(), String> {
    match crate::detail::extract_seller(VINTED_ITEM_PAGE) {
        Some(naam) if naam == "hastangoora" => {}
        other => return Err(format!("verkoper werd {other:?}")),
    }
    let fotos = crate::detail::count_photos(VINTED_ITEM_PAGE);
    if fotos != 5 {
        return Err(format!("fototelling werd {fotos}, vijf verwacht"));
    }
    // Een pagina zonder die stukken hoort niets terug te geven in plaats van iets te verzinnen.
    if crate::detail::extract_seller(MARKTPLAATS_ITEM_PAGE).is_some() {
        return Err("op een Marktplaats-pagina hoort geen Vinted-verkoper gevonden te worden".into());
    }
    if crate::detail::count_photos(MARKTPLAATS_ITEM_PAGE) != 0 {
        return Err("op een Marktplaats-pagina horen geen Vinted-foto's geteld te worden".into());
    }
    Ok(())
}

/// Zonder browser hoort Vinted netjes af te haken en de rest van de ronde door te gaan.
///
/// Twee dingen moeten kloppen, en ze wijzen tegengesteld:
///   1. Geen browser is géén bron die ons tegenhoudt. Er mag dus geen strike vallen en de
///      terugvaltrap mag niet gaan lopen — anders staat er "Vinted wordt twee uur overgeslagen"
///      terwijl het probleem is dat er geen Chromium geïnstalleerd is.
///   2. Het moet wél als mislukte bron meetellen. Zonder dat ziet een wachter die alleen Vinted
///      doet er bij een kapotte installatie kerngezond uit: exitcode nul, geen vondsten, niemand
///      die iets merkt.
///
/// Draait zonder netwerk en zonder browser: `[browser] enabled = false` zorgt dat er niets start.
fn check_round_survives_a_missing_browser(settings: &Settings) -> Result<(), String> {
    let (database, directory) = scratch_database("zonder-browser")?;

    let mut aangepast = settings.clone();
    aangepast.sources = vec!["vinted".to_string()];
    aangepast.browser.enabled = false;
    database.sync_products(&aangepast, 1_789_000_000)?;

    let uitkomst = crate::hunt::run_round(&aangepast, &database, 1_789_000_000, false, false)?;

    if !uitkomst.every_source_failed {
        let _ = std::fs::remove_dir_all(&directory);
        return Err("een ronde zonder bruikbare bron hoort als mislukt te eindigen".into());
    }
    if !uitkomst
        .problems
        .iter()
        .any(|regel| regel.contains("vinted") && regel.contains("overgeslagen"))
    {
        let _ = std::fs::remove_dir_all(&directory);
        return Err(format!("geen bruikbare probleemregel: {:?}", uitkomst.problems));
    }
    if database.source_strikes("vinted") != 0 {
        let _ = std::fs::remove_dir_all(&directory);
        return Err("een ontbrekende browser hoort geen blokkade-strike op te leveren".into());
    }
    if database.source_blocked_until("vinted") != 0 {
        let _ = std::fs::remove_dir_all(&directory);
        return Err("een ontbrekende browser hoort de terugvaltrap niet te starten".into());
    }

    // De andere helft — dat Marktplaats gewoon oplevert terwijl Vinted afhaakt — staat hier niet.
    // Dat is niet te toetsen zonder netwerk: het adres van Marktplaats staat vast in de adapter en
    // is nergens naar een luisteraar op localhost om te buigen. Een test die dat nabootst zou
    // alleen zijn eigen opzet bewijzen. Die kant wordt met de hand nagelopen met
    // `kaartenjager run --dry-run --verbose`, en het resultaat staat in de uitgaveaantekening.

    let _ = std::fs::remove_dir_all(&directory);
    Ok(())
}


// ------------------------------------------------------------------ producten

const PRODUCT_CONFIG: &str = r#"
[filters]
postcode = "1816EE"

[[product]]
id = "videokaarten"
name = "Videokaarten"
search_terms = ["rtx 3090"]

[[product]]
id = "voedingen"
name = "Voedingen"
search_terms = ["voeding 1000w"]
notify = false

[[product]]
id = "beeldbuistelevisies"
name = "Beeldbuistelevisies"
search_terms = ["crt tv", "trinitron"]

[[card]]
name = "RTX 3090"
product = "videokaarten"
patterns = ["3090"]
vram_gb = 24
used_price_low = 750
used_price_high = 925
alert_below = 700
suspicious_below = 450

[[part]]
name = "Voeding 1000 W of meer"
product = "voedingen"
patterns = ["voeding"]
min_watts = 1000
alert_below = 150
suspicious_below = 45

[[part]]
name = "Beeldbuistelevisie"
product = "beeldbuistelevisies"
patterns = ["crt", "trinitron"]
max_pickup_km = 45
show_without_distance = true
alert_below = 150
suspicious_below = 1
"#;

fn product_settings() -> Result<Settings, String> {
    let settings =
        parse_settings(PRODUCT_CONFIG, Path::new("<producten>")).map_err(|error| error.to_string())?;
    settings.validate().map_err(|error| error.to_string())?;
    Ok(settings)
}

fn crt_listing(id: &str, source: &str, distance_km: Option<f64>, price: f64) -> Listing {
    Listing {
        source: source.to_string(),
        listing_id: id.to_string(),
        title: "Sony Trinitron crt tv 14 inch".to_string(),
        url: format!("https://example.invalid/{id}"),
        price_euros: price,
        asking_price_euros: price,
        distance_km,
        ..Listing::default()
    }
}

fn check_legacy_config_becomes_products(settings: &Settings) -> Result<(), String> {
    let cards = settings
        .products
        .first()
        .ok_or("geen enkel product gemaakt uit een configuratie zonder [[product]]")?;
    if cards.id != "videokaarten" || !cards.notify || cards.search_terms != ["rtx 3090"] {
        return Err(format!("het eerste product had Videokaarten moeten zijn, was {cards:?}"));
    }
    let power = settings
        .products
        .iter()
        .find(|product| product.search_terms.iter().any(|term| term == "voeding"))
        .ok_or("de zoekterm \"voeding\" kwam bij geen enkel product terecht")?;
    if power.notify || power.name != "Voeding 750W+" {
        return Err(format!("de voeding hoort een eigen, stil product te zijn, was {power:?}"));
    }
    if settings.parts.iter().any(|part| part.product.is_none())
        || settings.cards.iter().any(|card| card.product.is_none())
    {
        return Err("niet elke regel kreeg een product".into());
    }
    if settings.products.len() != 1 + settings.parts.len() {
        return Err(format!(
            "verwacht Videokaarten plus één product per onderdeel, kreeg {}",
            settings.products.len()
        ));
    }
    Ok(())
}

fn check_legacy_config_with_one_product(_settings: &Settings) -> Result<(), String> {
    let mixed = format!(
        "{TEST_CONFIG}\n[[product]]\nid = \"mini-pcs\"\nname = \"Mini-pc's\"\nsearch_terms = [\"mini pc\"]\n"
    );
    let mut settings =
        parse_settings(&mixed, Path::new("<gemengd>")).map_err(|error| error.to_string())?;
    settings.resolve_products();
    settings.validate().map_err(|error| format!("geweigerd: {error}"))?;
    let cards = settings
        .products
        .iter()
        .find(|product| product.id == "videokaarten")
        .ok_or("Videokaarten verdween toen er één [[product]] bij kwam")?;
    if cards.search_terms != ["rtx 3090"] {
        return Err(format!("card_search_terms raakten kwijt: {cards:?}"));
    }
    if settings.cards.iter().any(|card| card.product.as_deref() != Some("videokaarten")) {
        return Err("kaarten kwamen bij een ander product dan Videokaarten".into());
    }
    if !settings
        .products
        .iter()
        .any(|product| product.search_terms.iter().any(|term| term == "voeding"))
    {
        return Err("de zoekterm \"voeding\" kwam bij geen enkel product terecht".into());
    }
    if settings.products_from_legacy_lists {
        return Err("een configuratie met [[product]] telt niet als helemaal oud".into());
    }
    Ok(())
}

fn check_unknown_product_is_refused(_settings: &Settings) -> Result<(), String> {
    let wrong = PRODUCT_CONFIG.replace("product = \"voedingen\"", "product = \"bestaat-niet\"");
    let settings =
        parse_settings(&wrong, Path::new("<producten>")).map_err(|error| error.to_string())?;
    match settings.validate() {
        Err(error) if error.to_string().contains("bestaat-niet") => Ok(()),
        Err(error) => Err(format!("geweigerd, maar om de verkeerde reden: {error}")),
        Ok(()) => Err("een regel naar een onbekend product werd goedgekeurd".into()),
    }
}

fn check_crt_levels(_settings: &Settings) -> Result<(), String> {
    use crate::listing::Level;
    let settings = product_settings()?;
    let table = PriceTable::new(&settings);

    let near = table
        .judge(&crt_listing("1", "marktplaats", Some(20.0), 80.0))
        .ok_or("een beeldbuis binnen bereik werd geen vondst")?;
    if near.level != Level::Top || near.product != "beeldbuistelevisies" {
        return Err(format!("binnen bereik: verwacht topvondst, kreeg {:?} in {}", near.level, near.product));
    }

    let unknown = table
        .judge(&crt_listing("2", "vinted", None, 80.0))
        .ok_or("een beeldbuis van Vinted zonder afstand viel weg")?;
    if unknown.level != Level::Deal {
        return Err("zonder afstand hoort een beeldbuis een goede deal te zijn, geen topvondst".into());
    }
    if !unknown.warnings.iter().any(|warning| warning.contains("afstand onbekend")) {
        return Err(format!("de waarschuwing over de afstand ontbreekt: {:?}", unknown.warnings));
    }

    if table.judge(&crt_listing("3", "marktplaats", Some(80.0), 80.0)).is_some() {
        return Err("een beeldbuis op 80 km werd toch een vondst".into());
    }
    if table.judge(&crt_listing("4", "marktplaats", Some(20.0), 180.0)).is_some() {
        return Err("een beeldbuis boven de € 150 werd toch een vondst".into());
    }
    // Zonder postcode geeft ook Marktplaats geen afstand. Het label is voor Vinted, dat er nooit
    // een geeft; een Marktplaats-advertentie die niet te plaatsen is valt af zoals voorheen.
    if table.judge(&crt_listing("5", "marktplaats", None, 80.0)).is_some() {
        return Err("een beeldbuis van Marktplaats zonder afstand werd toch een vondst".into());
    }
    Ok(())
}

fn psu_listing(id: &str) -> Listing {
    Listing {
        source: "marktplaats".to_string(),
        listing_id: id.to_string(),
        title: "Corsair voeding 1200W".to_string(),
        url: format!("https://example.invalid/{id}"),
        price_euros: 90.0,
        asking_price_euros: 90.0,
        ..Listing::default()
    }
}

fn store_judged(database: &Database, table: &PriceTable, listing: &Listing, now: i64) -> Result<(), String> {
    let finding = table.judge(listing).ok_or(format!("{} werd geen vondst", listing.title))?;
    store(database, &finding, now)
}

fn check_part_top_find_notifies_per_product(_settings: &Settings) -> Result<(), String> {
    let settings = product_settings()?;
    let table = PriceTable::new(&settings);
    let (database, _path) = scratch_database("producten-melden")?;
    let now = 1_790_000_000;
    database.sync_products(&settings, now)?;

    store_judged(&database, &table, &crt_listing("10", "marktplaats", Some(20.0), 80.0), now)?;
    store_judged(&database, &table, &crt_listing("11", "vinted", None, 80.0), now)?;
    store_judged(&database, &table, &psu_listing("12"), now)?;

    let pushes = crate::hunt::decide_pushes(&database, &settings, now)?;
    let keys: Vec<&str> = pushes.iter().map(|push| push.key.as_str()).collect();
    if keys != ["marktplaats:10"] {
        return Err(format!(
            "alleen de beeldbuis binnen bereik hoort te melden; de goede deal en de voeding van \
             een stil product niet. Meldde: {keys:?}"
        ));
    }
    let message = crate::report::render_round(&pushes, 0, &settings);
    if !message.starts_with("topvondst\n") || !message.contains("onder €150") {
        return Err(format!("het bericht noemt de topvondstprijs niet:\n{message}"));
    }
    Ok(())
}

fn set_product_enabled(path: &Path, id: &str, enabled: bool) -> Result<(), String> {
    let connection = rusqlite::Connection::open(path).map_err(|error| error.to_string())?;
    connection
        .execute(
            "UPDATE product SET enabled = ?2 WHERE id = ?1",
            rusqlite::params![id, enabled as i64],
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn check_disabled_product_is_quiet(_settings: &Settings) -> Result<(), String> {
    let settings = product_settings()?;
    let table = PriceTable::new(&settings);
    let (database, directory) = scratch_database("product-uit")?;
    let path = directory.join("kaartenjager.db");
    let now = 1_790_000_000;
    database.sync_products(&settings, now)?;
    set_product_enabled(&path, "beeldbuistelevisies", false)?;

    let terms = database.enabled_terms()?;
    if terms.iter().any(|term| term == "crt tv" || term == "trinitron") {
        return Err(format!("een uitgezet product wordt nog afgezocht: {terms:?}"));
    }
    if !terms.iter().any(|term| term == "rtx 3090") {
        return Err("de andere producten verdwenen mee".into());
    }

    store_judged(&database, &table, &crt_listing("20", "marktplaats", Some(20.0), 80.0), now)?;
    if !crate::hunt::decide_pushes(&database, &settings, now)?.is_empty() {
        return Err("een uitgezet product meldde toch".into());
    }
    // Opnieuw synchroniseren zet hem niet stilletjes weer aan: die stand is van de app.
    database.sync_products(&settings, now + 60)?;
    if database.product_enabled("beeldbuistelevisies") {
        return Err("bij een nieuwe start stond het product weer aan".into());
    }
    Ok(())
}

fn search_terms_of(path: &Path) -> Result<Vec<(String, String)>, String> {
    let connection = rusqlite::Connection::open(path).map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare("SELECT term, COALESCE(product, '') FROM search_term ORDER BY term")
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string());
    rows
}

fn check_new_product_seeds_once(_settings: &Settings) -> Result<(), String> {
    let settings = product_settings()?;
    let (database, directory) = scratch_database("product-zaaien")?;
    let path = directory.join("kaartenjager.db");
    let now = 1_790_000_000;
    database.sync_products(&settings, now)?;

    let connection = rusqlite::Connection::open(&path).map_err(|error| error.to_string())?;
    connection
        .execute("DELETE FROM search_term WHERE term = 'trinitron'", [])
        .map_err(|error| error.to_string())?;
    database.sync_products(&settings, now + 60)?;
    if search_terms_of(&path)?.iter().any(|(term, _)| term == "trinitron") {
        return Err("een weggehaalde zoekterm kwam bij de volgende start terug".into());
    }

    let mut later = settings.clone();
    later.products.push(crate::config::Product {
        id: "mini-pcs".to_string(),
        name: "Mini-pc's".to_string(),
        search_terms: vec!["m720q".to_string()],
        notify: true,
        notify_deals: false,
        push_below_market_percent: None,
    });
    database.sync_products(&later, now + 120)?;
    let terms = search_terms_of(&path)?;
    if !terms.contains(&("m720q".to_string(), "mini-pcs".to_string())) {
        return Err(format!("het nieuwe product kreeg zijn zoekterm niet: {terms:?}"));
    }

    // Uit de configuratie gehaald: zijn termen worden niet meer gezocht, en komt hij terug,
    // dan horen ze er weer bij zonder dat de weggehaalde terugkomt.
    database.sync_products(&settings, now + 180)?;
    if database.enabled_terms()?.iter().any(|term| term == "m720q") {
        return Err("de term van een verwijderd product werd nog gezocht".into());
    }
    connection
        .execute("DELETE FROM search_term WHERE term = 'm720q'", [])
        .map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO search_term (term, kind, added_at, product) VALUES ('thinkcentre', 'product', 1, 'mini-pcs')",
            [],
        )
        .map_err(|error| error.to_string())?;
    database.sync_products(&later, now + 240)?;
    let terms = database.enabled_terms()?;
    if !terms.contains(&"thinkcentre".to_string()) || terms.contains(&"m720q".to_string()) {
        return Err(format!("een teruggekeerd product werd opnieuw gezaaid: {terms:?}"));
    }
    Ok(())
}

/// Een database van schema 2, met de zoektermen die de eigenaar overhield.
fn old_database(name: &str) -> Result<(PathBuf, PathBuf), String> {
    let directory = scratch_directory(name)?;
    let path = directory.join("kaartenjager.db");
    let oud = rusqlite::Connection::open(&path).map_err(|error| error.to_string())?;
    oud.execute_batch(&format!(
        "{SCHEMA_ONE}{}",
        r#"
        INSERT INTO search_term (term, kind, added_at) VALUES
          ('rtx 3090', 'card', 100), ('crt televisie', 'part', 100);
        INSERT INTO app_state (name, value) VALUES ('terms_seeded', '100');
        INSERT INTO listing (key, source, listing_id, title, url, first_seen, last_seen)
          VALUES ('marktplaats:30', 'marktplaats', '30', 'Trinitron', 'https://x', 100, 200);
        INSERT INTO finding (key, matched_as, kind, confidence, reasons, warnings,
                             became_a_find_at, judged_at)
          VALUES ('marktplaats:30', 'Beeldbuistelevisie', 'part', 'clear', '[]', '[]', 100, 100);
        "#
    ))
    .map_err(|error| error.to_string())?;
    Ok((directory, path))
}

fn check_old_database_gets_products(legacy_settings: &Settings) -> Result<(), String> {
    // Producten uit de oude lijsten: geen enkele is nieuw, dus er komt geen term bij, ook niet
    // voor een onderdeel waarvan de eigenaar alle termen weghaalde.
    let (_, path) = old_database("migratie-3-oud")?;
    Database::open(&path)?.sync_products(legacy_settings, 1_790_000_000)?;
    let terms: Vec<String> = search_terms_of(&path)?.into_iter().map(|(term, _)| term).collect();
    if terms != ["crt televisie", "rtx 3090"] {
        return Err(format!("een configuratie zonder [[product]] zette termen terug: {terms:?}"));
    }

    // Met [[product]]: een product zonder een enkele bestaande term is nieuw en krijgt de zijne.
    let settings = product_settings()?;
    let (_, path) = old_database("migratie-3")?;
    let database = Database::open(&path)?;
    database.sync_products(&settings, 1_790_000_000)?;

    let terms = search_terms_of(&path)?;
    let expected = vec![
        ("crt televisie".to_string(), "beeldbuistelevisies".to_string()),
        ("rtx 3090".to_string(), "videokaarten".to_string()),
        ("voeding 1000w".to_string(), "voedingen".to_string()),
    ];
    if terms != expected {
        return Err(format!(
            "de bestaande zoektermen hoorden hun product te krijgen, alleen het nieuwe product \
             Voedingen zijn termen, en de rest niets. Kreeg {terms:?}"
        ));
    }
    let connection = rusqlite::Connection::open(&path).map_err(|error| error.to_string())?;
    let product: String = connection
        .query_row("SELECT product FROM finding WHERE key = 'marktplaats:30'", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    if product != "beeldbuistelevisies" {
        return Err(format!("de oude vondst kreeg product {product}"));
    }
    Ok(())
}

/// Een webhook op 127.0.0.1 die de berichten bewaart en elk met 204 beantwoordt, zoals Discord.
fn local_webhook(expected: usize) -> Result<(String, std::thread::JoinHandle<Vec<serde_json::Value>>), String> {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    listener.set_nonblocking(true).map_err(|error| error.to_string())?;
    let handle = std::thread::spawn(move || {
        let mut bodies = Vec::new();
        // Komen er minder berichten dan verwacht, dan faalt de controle in plaats van te hangen.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while bodies.len() < expected && std::time::Instant::now() < deadline {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
            };
            let _ = stream.set_nonblocking(false);
            let mut reader = BufReader::new(stream.try_clone().expect("stream"));
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            // Alleen echte berichten tellen; een lege verbinding hoort niet bij de verwachte.
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&body) {
                bodies.push(value);
            }
            let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
        bodies
    });
    Ok((format!("http://{address}/api/webhooks/1/test"), handle))
}

fn settings_with_quiet_crt_deals(webhook: Option<String>) -> Result<Settings, String> {
    let mut settings = product_settings()?;
    for product in settings.products.iter_mut() {
        if product.id == "beeldbuistelevisies" {
            product.notify_deals = true;
        }
    }
    settings.notify.discord_webhook = webhook;
    settings.notify.mention_user_id = Some("123456789".to_string());
    Ok(settings)
}

fn crt_top_and_deal(database: &Database, settings: &Settings, now: i64) -> Result<(), String> {
    let table = PriceTable::new(settings);
    database.sync_products(settings, now)?;
    store_judged(database, &table, &crt_listing("30", "marktplaats", Some(20.0), 80.0), now)?;
    store_judged(database, &table, &crt_listing("31", "vinted", None, 70.0), now)
}

fn check_webhook_delivery(_settings: &Settings) -> Result<(), String> {
    std::env::remove_var("KAARTENJAGER_DISCORD_WEBHOOK");
    let (url, server) = local_webhook(2)?;
    let settings = settings_with_quiet_crt_deals(Some(url))?;
    let (database, _directory) = scratch_database("webhook")?;
    let now = 1_790_000_000;
    crt_top_and_deal(&database, &settings, now)?;

    let mut problems = Vec::new();
    let pushes = crate::hunt::decide_pushes(&database, &settings, now)?;
    let printed = crate::hunt::deliver(&database, &settings, pushes, now, &mut problems)?;
    if !printed.is_empty() || !problems.is_empty() {
        return Err(format!("met een webhook hoort de ronde niets af te drukken; problemen: {problems:?}"));
    }
    let bodies = server.join().map_err(|_| "de testwebhook liep vast".to_string())?;
    let top = bodies
        .iter()
        .find(|body| body["content"].as_str().is_some_and(|text| text.contains("topvondst")))
        .ok_or(format!("geen topvondst bij de webhook: {bodies:?}"))?;
    if !top["content"].as_str().unwrap_or("").starts_with("<@123456789> topvondst")
        || top["allowed_mentions"]["users"][0] != "123456789"
        || !top["flags"].is_null()
    {
        return Err(format!("de topvondst hoort de eigenaar luid te noemen: {top}"));
    }
    let deal = bodies
        .iter()
        .find(|body| body["content"].as_str().is_some_and(|text| text.starts_with("goede deal")))
        .ok_or(format!("geen goede deal bij de webhook: {bodies:?}"))?;
    if deal["flags"] != 4096 || deal["content"].as_str().unwrap_or("").contains("<@") {
        return Err(format!("de goede deal hoort stil te zijn en niemand te noemen: {deal}"));
    }
    if !deal["content"].as_str().unwrap_or("").contains("afstand onbekend") {
        return Err(format!("de goede deal hoort te zeggen dat de afstand onbekend is: {deal}"));
    }
    if !database.findings_to_push()?.is_empty() {
        return Err("afgeleverde vondsten horen hun stempel te krijgen".into());
    }

    // Zonder notify_deals gaat een goede deal nergens heen.
    let (database, _directory) = scratch_database("webhook-zonder-deals")?;
    let mut without_deals = settings.clone();
    without_deals.products.iter_mut().for_each(|product| product.notify_deals = false);
    crt_top_and_deal(&database, &without_deals, now)?;
    let pushes = crate::hunt::decide_pushes(&database, &without_deals, now)?;
    if pushes.iter().any(|push| push.level == crate::listing::Level::Deal) {
        return Err("een goede deal van een product zonder notify_deals ging toch weg".into());
    }
    Ok(())
}

fn check_webhook_failure_keeps_finding(_settings: &Settings) -> Result<(), String> {
    std::env::remove_var("KAARTENJAGER_DISCORD_WEBHOOK");
    let settings = settings_with_quiet_crt_deals(Some("http://127.0.0.1:9/api/webhooks/1/dicht".to_string()))?;
    let (database, _directory) = scratch_database("webhook-dicht")?;
    let now = 1_790_000_000;
    crt_top_and_deal(&database, &settings, now)?;

    let mut problems = Vec::new();
    let pushes = crate::hunt::decide_pushes(&database, &settings, now)?;
    crate::hunt::deliver(&database, &settings, pushes, now, &mut problems)?;
    if problems.len() != 1 {
        return Err(format!("een dichte webhook hoort één probleem voor de app te geven: {problems:?}"));
    }
    if database.findings_to_push()?.len() != 2 {
        return Err("een vondst die niet afgeleverd werd hoort de volgende ronde terug te komen".into());
    }
    Ok(())
}

fn check_without_webhook_prints_tops(_settings: &Settings) -> Result<(), String> {
    std::env::remove_var("KAARTENJAGER_DISCORD_WEBHOOK");
    let settings = settings_with_quiet_crt_deals(None)?;
    let (database, _directory) = scratch_database("zonder-webhook")?;
    let now = 1_790_000_000;
    crt_top_and_deal(&database, &settings, now)?;

    let mut problems = Vec::new();
    let pushes = crate::hunt::decide_pushes(&database, &settings, now)?;
    let printed = crate::hunt::deliver(&database, &settings, pushes, now, &mut problems)?;
    let keys: Vec<&str> = printed.iter().map(|push| push.key.as_str()).collect();
    if keys != ["marktplaats:30"] {
        return Err(format!("zonder webhook hoort alleen de topvondst afgedrukt te worden: {keys:?}"));
    }
    let message = crate::report::render_round(&printed, 0, &settings);
    if message.contains("<@") {
        return Err(format!("de cron-uitvoer hoort niemand te noemen:\n{message}"));
    }
    if !database.findings_to_push()?.is_empty() {
        return Err("ook zonder webhook krijgen de vondsten hun stempel".into());
    }
    Ok(())
}

fn check_product_threshold(_settings: &Settings) -> Result<(), String> {
    let mut settings = product_settings()?;
    if settings.push_percent_for("videokaarten") != settings.notify.push_below_market_percent {
        return Err("zonder eigen drempel hoort [notify] te gelden".into());
    }
    let listing = Listing {
        title: "RTX 3090 24GB".to_string(),
        ..sample_listing("41", 525.0)
    };
    let before = PriceTable::new(&settings).judge(&listing).ok_or("de 3090 werd geen vondst")?;
    if before.level != crate::listing::Level::Deal {
        return Err("30% onder de markt hoort bij de drempel uit [notify] (35%) een goede deal te zijn".into());
    }

    settings.products.iter_mut().for_each(|product| {
        if product.id == "videokaarten" {
            product.push_below_market_percent = Some(25.0);
        }
    });
    let judged = PriceTable::new(&settings).judge(&listing).ok_or("de 3090 werd geen vondst")?;
    if judged.level != crate::listing::Level::Top {
        return Err(format!("bij een productdrempel van 25% hoort 30% een topvondst te zijn, gaf {:?}", judged.level));
    }
    let (database, _directory) = scratch_database("drempel-per-product")?;
    let now = 1_790_000_000;
    database.sync_products(&settings, now)?;
    store(&database, &judged, now)?;
    if crate::hunt::decide_pushes(&database, &settings, now)?.len() != 1 {
        return Err("de topvondst volgens de productdrempel hoort te melden".into());
    }

    let mut wrong = settings.clone();
    wrong.products.iter_mut().for_each(|product| product.push_below_market_percent = Some(350.0));
    if wrong.validate().is_ok() {
        return Err("een drempel van 350% hoort geweigerd te worden".into());
    }
    let mut wrong = settings.clone();
    wrong.notify.mention_user_id = Some("@me".to_string());
    if wrong.validate().is_ok() {
        return Err("een mention_user_id die geen getal is hoort geweigerd te worden".into());
    }
    Ok(())
}

/// Een goede deal die stil ging en daarna een beetje zakt tot topvondst, meldt alsnog luid.
fn check_deal_that_becomes_top_is_loud(_settings: &Settings) -> Result<(), String> {
    std::env::remove_var("KAARTENJAGER_DISCORD_WEBHOOK");
    let settings = product_settings()?;
    let table = PriceTable::new(&settings);
    let (database, _directory) = scratch_database("deal-wordt-top")?;
    let now = 1_790_000_000;
    database.sync_products(&settings, now)?;

    let deal = Listing { title: "RTX 3090 24GB".to_string(), ..sample_listing("50", 525.0) };
    store_judged(&database, &table, &deal, now)?;
    if !crate::hunt::decide_pushes(&database, &settings, now)?.is_empty() {
        return Err("een goede deal van een product zonder notify_deals hoort stil te blijven".into());
    }

    // Acht procent lager, dus geen tien, maar op 485 euro is hij 35% onder de markt: topvondst.
    let top = Listing { title: "RTX 3090 24GB".to_string(), ..sample_listing("50", 485.0) };
    store_judged(&database, &table, &top, now + 300)?;
    let pushes = crate::hunt::decide_pushes(&database, &settings, now + 300)?;
    if pushes.len() != 1 || pushes[0].level != crate::listing::Level::Top {
        return Err("een deal die topvondst werd hoort alsnog te melden".into());
    }
    crate::hunt::deliver(&database, &settings, pushes, now + 300, &mut Vec::new())?;

    // Daarna weer een goede deal, ook nog tien procent lager: geen tweede, stil bericht.
    let mut quiet_deals = settings.clone();
    quiet_deals.products.iter_mut().for_each(|product| product.notify_deals = true);
    let mut back = table.judge(&top).ok_or("de 3090 werd geen vondst")?;
    back.level = crate::listing::Level::Deal;
    back.listing.price_euros = 430.0;
    back.listing.asking_price_euros = 430.0;
    store(&database, &back, now + 600)?;
    if !crate::hunt::decide_pushes(&database, &quiet_deals, now + 600)?.is_empty() {
        return Err("een als topvondst gemelde advertentie hoort niet terug te komen als goede deal".into());
    }
    Ok(())
}

fn check_notify_summary(_settings: &Settings) -> Result<(), String> {
    let settings = settings_with_quiet_crt_deals(None)?;
    let describe = |id: &str| {
        settings
            .products
            .iter()
            .find(|product| product.id == id)
            .map(|product| settings.describe_notify(product))
            .unwrap_or_default()
    };
    if describe("videokaarten") != "meldt topvondsten vanaf 35% onder de markt" {
        return Err(format!("kaarten: {}", describe("videokaarten")));
    }
    if describe("beeldbuistelevisies") != "meldt topvondsten, goede deals stil zodra er een discord_webhook is" {
        return Err(format!("beeldbuizen: {}", describe("beeldbuistelevisies")));
    }
    if describe("voedingen") != "meldt niets" {
        return Err(format!("voedingen: {}", describe("voedingen")));
    }
    Ok(())
}

fn check_round_duration_recorded(settings: &Settings) -> Result<(), String> {
    let (database, _directory) = scratch_database("rondeduur")?;
    crate::hunt::record_heartbeat(&database, settings, 1_000, Duration::from_secs(48), &[]);
    if database.state("last_round_seconds").as_deref() != Some("48") {
        return Err(format!("verwacht 48 seconden, kreeg {:?}", database.state("last_round_seconds")));
    }
    Ok(())
}

fn check_upgrade_stamps_backlog(_settings: &Settings) -> Result<(), String> {
    let (_directory, path) = old_database("schema-4-achterstand")?;
    let database = Database::open(&path)?;
    if !database.findings_to_push()?.is_empty() {
        return Err("een vondst van voor schema 4 hoort na de overgang gestempeld te zijn".into());
    }
    Ok(())
}

fn check_empty_webhook_variable(_settings: &Settings) -> Result<(), String> {
    let mut notify = crate::config::Notify::default();
    notify.discord_webhook = Some("https://discord.invalid/api/webhooks/1/x".to_string());
    std::env::set_var("KAARTENJAGER_DISCORD_WEBHOOK", "");
    let found = notify.webhook();
    std::env::remove_var("KAARTENJAGER_DISCORD_WEBHOOK");
    if found.as_deref() != Some("https://discord.invalid/api/webhooks/1/x") {
        return Err(format!("met een lege variabele hoort de webhook uit de configuratie te gelden, kreeg {found:?}"));
    }
    Ok(())
}

fn check_part_below_floor_stays_quiet(_settings: &Settings) -> Result<(), String> {
    let mut settings = settings_with_quiet_crt_deals(None)?;
    for part in settings.parts.iter_mut() {
        if part.name == "Beeldbuistelevisie" {
            part.suspicious_below = 20.0;
        }
    }
    let table = PriceTable::new(&settings);
    let (database, _directory) = scratch_database("onderdeel-onder-bodem")?;
    let now = 1_790_000_000;
    database.sync_products(&settings, now)?;
    store_judged(&database, &table, &crt_listing("60", "vinted", None, 5.0), now)?;
    if !crate::hunt::decide_pushes(&database, &settings, now)?.is_empty() {
        return Err("een beeldbuis van vijf euro, onder de bodem, ging toch naar Discord".into());
    }
    Ok(())
}

fn check_discord_message_length(_settings: &Settings) -> Result<(), String> {
    let settings = settings_with_quiet_crt_deals(None)?;
    let candidate = crate::db::PushCandidate {
        key: "vinted:70".to_string(),
        matched_as: "Beeldbuistelevisie".to_string(),
        title: "Trinitron ".repeat(400),
        url: "https://example.invalid/70".to_string(),
        source: "vinted".to_string(),
        delivery: Delivery::Unknown,
        price_euros: 80.0,
        percent_under_market: 0.0,
        is_part: true,
        product: "beeldbuistelevisies".to_string(),
        level: crate::listing::Level::Deal,
        warnings: vec!["afstand onbekend".to_string()],
        score_per_euro: None,
        is_computer: false,
        bidding: false,
    };
    let body = crate::discord::payload(&candidate, &settings);
    let length = body["content"].as_str().unwrap_or("").chars().count();
    if length > 2000 {
        return Err(format!("het bericht is {length} tekens, Discord weigert alles boven de 2000"));
    }
    Ok(())
}

fn check_quiet_product_keeps_top_finds(_settings: &Settings) -> Result<(), String> {
    let mut settings = settings_with_quiet_crt_deals(None)?;
    settings.products.iter_mut().for_each(|product| {
        if product.id == "beeldbuistelevisies" {
            product.notify = false;
        }
    });
    let (database, _directory) = scratch_database("alleen-stil")?;
    let now = 1_790_000_000;
    crt_top_and_deal(&database, &settings, now)?;
    let pushes = crate::hunt::decide_pushes(&database, &settings, now)?;
    let top = pushes
        .iter()
        .find(|push| push.key == "marktplaats:30")
        .ok_or("de topvondst van een product dat alleen stil meldt ging verloren")?;
    if crate::discord::payload(top, &settings)["flags"] != 4096 {
        return Err("die topvondst hoort stil te gaan, het product meldt niet luid".into());
    }
    Ok(())
}

const COMPUTER_CONFIG: &str = r#"
[[product]]
id = "mini-pcs"
name = "Mini-pc's"
search_terms = ["mini pc 16gb"]

[[computer]]
name = "Mini-pc"
product = "mini-pcs"
patterns = ["m720q", "m920q", "optiplex", "elitedesk", "prodesk"]
min_memory_gb = 16
top_score_per_euro = 45
min_price = 40

[computer.processors]
"i5-8500" = 9500
"i5-8500T" = 7700
"i5-9500T" = 8100
"Ryzen 5 PRO 4650GE" = 15300
"#;

fn computer_settings() -> Result<Settings, String> {
    let settings =
        parse_settings(COMPUTER_CONFIG, Path::new("<computers>")).map_err(|error| error.to_string())?;
    settings.validate().map_err(|error| error.to_string())?;
    Ok(settings)
}

fn computer_listing(id: &str, source: &str, title: &str, description: &str, price: f64) -> Listing {
    Listing {
        source: source.to_string(),
        listing_id: id.to_string(),
        title: title.to_string(),
        description: description.to_string(),
        url: format!("https://example.invalid/{id}"),
        price_euros: price,
        asking_price_euros: price,
        ..Listing::default()
    }
}

fn check_rejected_keeps_description(_settings: &Settings) -> Result<(), String> {
    let (database, _directory) = scratch_database("afgevallen-beschrijving")?;
    let listing = computer_listing("95", "vinted", "Lenovo ThinkCentre M720q", "8 GB werkgeheugen", 120.0);
    let key = listing.key();
    let found_by = std::collections::BTreeMap::from([(key.clone(), std::collections::BTreeSet::from(["m720q".to_string()]))]);
    crate::hunt::write_round(&database, &[], &[listing], &found_by, &[(key.clone(), 120.0)], 1_000)?;
    // Zonder bewaarde beschrijving haalt elke ronde hem opnieuw op, en gaan de twaalf
    // opvragingen per ronde op aan advertenties die toch afvallen.
    if database.stored_description(&key).as_deref() != Some("8 GB werkgeheugen") {
        return Err("de beschrijving van een afgevallen computer hoort bewaard te worden".into());
    }
    if database.has_finding(&key) {
        return Err("een afgevallen computer hoort geen vondst te worden".into());
    }
    Ok(())
}

fn check_apple_chip_names(_settings: &Settings) -> Result<(), String> {
    let processors: std::collections::BTreeMap<String, f64> = [
        ("Apple M1".to_string(), 14118.0),
        ("Apple M1 Pro".to_string(), 21935.0),
        ("Apple M1 Max".to_string(), 22152.0),
        ("Apple M2 Pro".to_string(), 21972.0),
        ("Apple M4 Max".to_string(), 38353.0),
        ("Apple M5".to_string(), 26772.0),
        ("Apple M5 Pro".to_string(), 49136.0),
    ]
    .into_iter()
    .collect();
    // Elke chip heeft een eigen Pro of Max; de tabel moet ze allemaal tegelijk kunnen bevatten.
    let mut settings = computer_settings()?;
    settings.computers[0].processors.extend(processors.clone());
    settings.validate().map_err(|error| format!("Pro- en Max-chips naast elkaar geweigerd: {error}"))?;
    let cases = [
        ("MacBook Pro 13 inch M1 2020 8GB", Some("Apple M1")),
        ("MacBook Pro 14 M2 Pro 16GB", Some("Apple M2 Pro")),
        ("MacBook Pro 16 M4 Max 36GB", Some("Apple M4 Max")),
        ("MacBook Pro 14 M5 24GB", Some("Apple M5")),
        ("MacBook Pro 16 M5 PRO/64Go", Some("Apple M5 Pro")),
        ("MacBook Pro 14 M1 Pro 16GB", Some("Apple M1 Pro")),
        ("MacBook Pro 16 inch M1 Max 32GB", Some("Apple M1 Max")),
        ("MacBook Pro 2019 i5 8GB", None),
        ("MacBook Air M1 max 8GB korting", Some("Apple M1 Max")),
        ("MacBook 12 inch 2016 Intel Core m5 8GB", None),
    ];
    for (title, expected) in cases {
        let found = crate::pricing::find_processor(title, &processors).map(|(name, _)| name);
        if found.as_deref() != expected {
            return Err(format!("{title:?}: verwacht {expected:?}, kreeg {found:?}"));
        }
    }
    Ok(())
}

fn check_computer_top_find(_settings: &Settings) -> Result<(), String> {
    let settings = computer_settings()?;
    let table = PriceTable::new(&settings);
    let listing = computer_listing("80", "marktplaats", "Lenovo ThinkCentre M720q i5-9500T 16GB 256GB SSD", "", 175.0);
    let finding = table.judge(&listing).ok_or("de M720q werd geen vondst")?;
    if finding.level != crate::listing::Level::Top || finding.product != "mini-pcs" {
        return Err(format!("verwacht een topvondst van Mini-pc's, kreeg {:?} in {}", finding.level, finding.product));
    }
    let score = finding.score_per_euro.ok_or("geen score per euro")?;
    if (score - 46.3).abs() > 0.1 || finding.matched_as != "Mini-pc, i5-9500T" {
        return Err(format!("verwacht i5-9500T met 46 per euro, kreeg {} met {score:.1}", finding.matched_as));
    }
    if finding.cpu_mark != Some(8100.0) {
        return Err(format!("de CPU Mark hoort bij de vondst te staan, kreeg {:?}", finding.cpu_mark));
    }
    if !finding.reasons.iter().any(|reason| reason == "i5-9500T: CPU Mark 8.100, 46 per euro") {
        return Err(format!("de CPU Mark hoort met een punt per duizendtal, kreeg {:?}", finding.reasons));
    }
    // "i5-8500T" hoort niet als "i5-8500" herkend te worden, en een te dure is een goede deal.
    let dearer = computer_listing("81", "marktplaats", "HP ProDesk 400 G4 Mini i5-8500T 16 GB", "", 210.0);
    let finding = table.judge(&dearer).ok_or("de ProDesk werd geen vondst")?;
    if finding.matched_as != "Mini-pc, i5-8500T" || finding.level != crate::listing::Level::Deal {
        return Err(format!("verwacht een goede deal met i5-8500T, kreeg {} {:?}", finding.matched_as, finding.level));
    }
    if table.judge(&computer_listing("82", "marktplaats", "OptiPlex Micro VESA beugel 16GB", "", 25.0)).is_some() {
        return Err("onder min_price is het geen pc".into());
    }
    // De titel wint van een processor die de beschrijving ter vergelijking noemt.
    let compared = computer_listing("89", "marktplaats", "M720q i5-8500T 16GB", "sneller dan een i5-9500T niet", 150.0);
    let finding = table.judge(&compared).ok_or("de vergeleken M720q werd geen vondst")?;
    if finding.matched_as != "Mini-pc, i5-8500T" {
        return Err(format!("de processor uit de titel hoort te winnen, kreeg {}", finding.matched_as));
    }
    // Een kaal getal is geen i5-8500.
    let bare = computer_listing("90", "marktplaats", "M720q 16GB", "artikelnummer 8500", 150.0);
    let finding = table.judge(&bare).ok_or("de M720q werd geen vondst")?;
    if finding.score_per_euro.is_some() {
        return Err(format!("een los getal hoort geen processor te zijn, kreeg {}", finding.matched_as));
    }
    let mut twice = settings.clone();
    twice.computers[0].processors.insert("Ryzen 5 4650GE".to_string(), 15000.0);
    if twice.validate().is_ok() {
        return Err("twee processors met hetzelfde typenummer horen geweigerd te worden".into());
    }
    Ok(())
}

fn check_computer_min_score(_settings: &Settings) -> Result<(), String> {
    let mut settings = computer_settings()?;
    settings.computers[0].min_score_per_euro = Some(30.0);
    settings.validate().map_err(|error| format!("geweigerd: {error}"))?;
    let table = PriceTable::new(&settings);
    // i5-9500T heeft 8.100: voor €300 is dat 27 per euro, onder de 30.
    let weak = computer_listing("83", "marktplaats", "Lenovo ThinkCentre M720q i5-9500T 16GB", "", 300.0);
    if let Some(finding) = table.judge(&weak) {
        return Err(format!("27 per euro hoort onder de grens te vallen, werd {}", finding.matched_as));
    }
    let fair = computer_listing("84", "marktplaats", "Lenovo ThinkCentre M720q i5-9500T 16GB", "", 250.0);
    if table.judge(&fair).is_none() {
        return Err("32 per euro hoort een vondst te blijven".into());
    }
    let unknown = computer_listing("85", "marktplaats", "Lenovo ThinkCentre M720q 16GB", "", 100.0);
    if let Some(finding) = table.judge(&unknown) {
        return Err(format!("zonder bekende processor hoort het geen vondst te zijn, werd {}", finding.matched_as));
    }
    // Vinted noemt de processor vaak pas in de beschrijving; die is bij het zoeken nog niet gelezen.
    let unread = computer_listing("86", "vinted", "Lenovo ThinkCentre M720q", "", 100.0);
    if table.judge(&unread).is_none() {
        return Err("een Vinted-advertentie zonder gelezen beschrijving hoort voorlopig te blijven".into());
    }
    let mut negative = settings.clone();
    negative.computers[0].min_score_per_euro = Some(-1.0);
    if negative.validate().is_ok() {
        return Err("een negatieve min_score_per_euro hoort geweigerd te worden".into());
    }
    Ok(())
}

fn check_computer_tiers(_settings: &Settings) -> Result<(), String> {
    use crate::listing::Level;
    let mut settings = computer_settings()?;
    settings.computers[0].ultra_score_per_euro = Some(60.0);
    settings.computers[0].top_max_price = Some(170.0);
    settings.reference_machine =
        Some(crate::config::ReferenceMachine { name: "ZenBook (i7-8565U)".to_string(), cpu_mark: 5934.0 });
    settings.validate().map_err(|error| error.to_string())?;
    let table = PriceTable::new(&settings);

    // i5-9500T met CPU Mark 8.100: voor €120 is dat 67 per euro.
    let cheap = computer_listing("120", "marktplaats", "M720q i5-9500T 32GB 256GB", "", 120.0);
    let finding = table.judge(&cheap).ok_or("de goedkope M720q werd geen vondst")?;
    if finding.level != Level::Ultra || finding.memory_gb != Some(32) {
        return Err(format!("verwacht ultra met 32 GB, kreeg {:?} met {:?}", finding.level, finding.memory_gb));
    }
    std::env::remove_var("KAARTENJAGER_DISCORD_WEBHOOK");
    let (database, _directory) = scratch_database("mini-pc-ultra")?;
    let now = 1_790_000_000;
    database.sync_products(&settings, now)?;
    store_judged(&database, &table, &cheap, now)?;
    let pushes = crate::hunt::decide_pushes(&database, &settings, now)?;
    let push = pushes.first().ok_or("de ultra topvondst meldde niet")?;
    let message = crate::report::render_push(push, &settings, None);
    if push.level != Level::Ultra || !message.starts_with("ultra topvondst\n") {
        return Err(format!("het bericht hoort met ultra topvondst te beginnen:\n{message}"));
    }

    let top = computer_listing("121", "marktplaats", "M720q i5-9500T 16GB", "", 160.0);
    let finding = table.judge(&top).ok_or("de M720q van €160 werd geen vondst")?;
    if finding.level != Level::Top {
        return Err(format!("50 per euro binnen het budget hoort top te zijn, kreeg {:?}", finding.level));
    }

    // 46 per euro haalt de topdrempel, maar €175 ligt boven het budget van €170.
    let dear = computer_listing("122", "marktplaats", "M720q i5-9500T 16GB", "", 175.0);
    let finding = table.judge(&dear).ok_or("de M720q van €175 werd geen vondst")?;
    if finding.level != Level::Deal || !finding.reasons.iter().any(|reason| reason.contains("boven het budget van €170")) {
        return Err(format!("boven het budget hoort een goede deal met reden, kreeg {:?} {:?}", finding.level, finding.reasons));
    }

    let stored = database.state("reference_machine").unwrap_or_default();
    if !stored.contains("ZenBook (i7-8565U)") || !stored.contains("5934") {
        return Err(format!("de eigen machine hoort voor de app in de database te staan, kreeg {stored:?}"));
    }

    let mut wrong = settings.clone();
    wrong.computers[0].ultra_score_per_euro = Some(40.0);
    if wrong.validate().is_ok() {
        return Err("een ultra-drempel onder de topdrempel hoort geweigerd te worden".into());
    }
    Ok(())
}

fn check_reference_machine(_settings: &Settings) -> Result<(), String> {
    let config = format!("{COMPUTER_CONFIG}\n[reference_machine]\nname = \"ZenBook (i7-8565U)\"\ncpu_mark = 5934\n");
    let settings = parse_settings(&config, Path::new("<vergelijking>")).map_err(|error| error.to_string())?;
    settings.validate().map_err(|error| format!("geweigerd: {error}"))?;
    let table = PriceTable::new(&settings);
    let listing = computer_listing("87", "marktplaats", "Lenovo ThinkCentre M720q i5-9500T 16GB", "", 175.0);
    let finding = table.judge(&listing).ok_or("de M720q werd geen vondst")?;
    // 8.100 tegen 5.934 is 1,37 keer: afgerond 1,4.
    if !finding.reasons.iter().any(|reason| reason == "1,4× zo snel als ZenBook (i7-8565U)") {
        return Err(format!("de vergelijking ontbreekt of klopt niet: {:?}", finding.reasons));
    }
    let mut zero = settings.clone();
    if let Some(machine) = zero.reference_machine.as_mut() {
        machine.cpu_mark = 0.0;
    }
    if zero.validate().is_ok() {
        return Err("een eigen machine zonder CPU Mark hoort geweigerd te worden".into());
    }
    Ok(())
}

fn check_computer_needs_memory(_settings: &Settings) -> Result<(), String> {
    let settings = computer_settings()?;
    let table = PriceTable::new(&settings);
    if table.judge(&computer_listing("83", "marktplaats", "Lenovo M720q i5-9500T 8GB", "", 120.0)).is_some() {
        return Err("met 8 GB hoort een mini-pc af te vallen".into());
    }
    if table.judge(&computer_listing("84", "marktplaats", "Lenovo M720q i5-9500T", "nette machine", 120.0)).is_some() {
        return Err("zonder geheugen in de advertentie hoort een mini-pc af te vallen".into());
    }
    let mut with_field = computer_listing("85", "marktplaats", "Lenovo M720q i5-9500T", "", 175.0);
    with_field.memory_gb = Some(16);
    if table.judge(&with_field).is_none() {
        return Err("het veld memoryRAM van Marktplaats hoort te tellen".into());
    }
    // Een hercontrole leest de advertentie uit de database; het veld moet daar ook staan.
    let (database, _directory) = scratch_database("geheugenveld")?;
    database.record_listing(&with_field, &[], 1_000)?;
    database.record_price(&with_field.key(), 175.0, 175.0, 1_000)?;
    let stored = database.listing(&with_field.key()).ok_or("de advertentie kwam niet terug")?;
    if stored.memory_gb != Some(16) || table.judge(&stored).is_none() {
        return Err("na een hercontrole hoort het geheugen uit het veld er nog te zijn".into());
    }
    with_field.memory_gb = Some(8);
    with_field.title = "Lenovo M720q i5-9500T 16GB".to_string();
    if table.judge(&with_field).is_some() {
        return Err("het veld memoryRAM hoort voor te gaan op de tekst".into());
    }
    Ok(())
}

fn check_ram_parsing(_settings: &Settings) -> Result<(), String> {
    use crate::pricing::stated_ram_gb;
    let cases = [
        ("m720q 16gb ram 256gb ssd", Some(16)),
        ("8/16GB naar keuze", Some(8)),
        ("16 GB DDR4", Some(16)),
        ("16Go RAM, SSD 256Go", Some(16)),
        ("2x8GB geheugen", Some(16)),
        ("256GB SSD", None),
        ("512gb nvme, 1gbit lan", None),
        ("8GB, uit te breiden tot 32GB", Some(8)),
        ("i5-8500t 3.5ghz", None),
        ("M720q 16GB (2 x 8GB) DDR4", Some(16)),
        ("8 / 16 GB naar keuze", Some(8)),
        ("70000x70000gb", None),
        ("16GB (8GB + 8GB) DDR4", Some(16)),
        ("i5-8500T 16/256GB SSD", Some(16)),
        ("16/8GB", Some(8)),
        ("met 4 goede rubber voetjes", None),
        ("16gbram", Some(16)),
    ];
    for (text, expected) in cases {
        if stated_ram_gb(text) != expected {
            return Err(format!("\"{text}\": verwacht {expected:?}, kreeg {:?}", stated_ram_gb(text)));
        }
    }
    Ok(())
}

fn check_computer_unknown_processor(_settings: &Settings) -> Result<(), String> {
    let settings = computer_settings()?;
    let table = PriceTable::new(&settings);
    let finding = table
        .judge(&computer_listing("86", "marktplaats", "Dell OptiPlex 7070 Micro 16GB", "i7-9700T", 150.0))
        .ok_or("een mini-pc met een onbekende processor viel weg")?;
    if finding.level != crate::listing::Level::Deal
        || finding.confidence != Confidence::NeedsReview
        || finding.score_per_euro.is_some()
        || finding.matched_as != "Mini-pc, i7-9700T niet in de tabel"
    {
        return Err(format!("verwacht een goede deal om uit te zoeken, kreeg {:?} {}", finding.level, finding.matched_as));
    }
    // Een processor die de advertentie noemt maar de tabel niet kent, krijgt zijn naam; alleen
    // zonder enige processor in de tekst is hij onbekend. "9e generatie" is geen typenummer.
    let cases = [
        ("Ryzen 7 PRO 5750GE", "Mini-pc, Ryzen 7 PRO 5750GE niet in de tabel"),
        ("intel i7 6700T", "Mini-pc, i7-6700T niet in de tabel"),
        ("i5 9e generatie", "Mini-pc, processor onbekend"),
        ("", "Mini-pc, processor onbekend"),
    ];
    for (description, expected) in cases {
        let finding = table
            .judge(&computer_listing("87", "marktplaats", "Dell OptiPlex 7070 Micro 16GB", description, 150.0))
            .ok_or("een mini-pc met een onbekende processor viel weg")?;
        if finding.matched_as != expected {
            return Err(format!("bij \"{description}\" verwacht {expected}, kreeg {}", finding.matched_as));
        }
    }
    Ok(())
}

fn check_computer_waits_for_description(_settings: &Settings) -> Result<(), String> {
    let settings = computer_settings()?;
    let table = PriceTable::new(&settings);
    let bare = computer_listing("87", "vinted", "Lenovo ThinkCentre M720q", "", 180.0);
    let provisional = table.judge(&bare).ok_or("een Vinted-mini-pc zonder beschrijving viel meteen weg")?;
    if provisional.level != crate::listing::Level::Deal || provisional.confidence != Confidence::NeedsReview {
        return Err("zonder beschrijving hoort hij voorlopig een goede deal om uit te zoeken te zijn".into());
    }
    // Voorlopig betekent ook: niet melden en niet stempelen, tot de beschrijving er is.
    let (database, _directory) = scratch_database("voorlopige-mini-pc")?;
    database.sync_products(&settings, 1_000)?;
    let bare_with_processor = computer_listing("95", "vinted", "Lenovo ThinkCentre M720q i5-9500T", "", 60.0);
    store_judged(&database, &table, &bare_with_processor, 1_000)?;
    if !crate::hunt::decide_pushes(&database, &settings, 1_000)?.is_empty()
        || database.findings_to_push()?.len() != 1
    {
        return Err("een voorlopige mini-pc hoort niet te melden en geen stempel te krijgen".into());
    }
    let described = computer_listing("87", "vinted", "Lenovo ThinkCentre M720q", "i5-9500T, 8 Go de RAM", 180.0);
    if table.judge(&described).is_some() {
        return Err("met 8 GB in de beschrijving hoort hij af te vallen".into());
    }
    let described = computer_listing("87", "vinted", "Lenovo ThinkCentre M720q", "Ryzen 5 PRO 4650GE, 16 Go RAM", 300.0);
    let finding = table.judge(&described).ok_or("met 16 GB in de beschrijving hoort hij te blijven")?;
    if finding.level != crate::listing::Level::Top {
        return Err(format!("een 4650GE voor 300 euro hoort een topvondst te zijn, kreeg {:?}", finding.level));
    }
    Ok(())
}

fn check_computer_push_message(_settings: &Settings) -> Result<(), String> {
    std::env::remove_var("KAARTENJAGER_DISCORD_WEBHOOK");
    let mut settings = computer_settings()?;
    settings.notify.mention_user_id = Some("123456789".to_string());
    let table = PriceTable::new(&settings);
    let (database, _directory) = scratch_database("mini-pc-melden")?;
    let now = 1_790_000_000;
    database.sync_products(&settings, now)?;
    store_judged(
        &database,
        &table,
        &computer_listing("88", "marktplaats", "Lenovo M720q i5-9500T 16GB", "", 175.0),
        now,
    )?;
    let pushes = crate::hunt::decide_pushes(&database, &settings, now)?;
    let push = pushes.first().ok_or("de topvondst-mini-pc meldde niet")?;
    let body = crate::discord::payload(push, &settings);
    let content = body["content"].as_str().unwrap_or("");
    if !content.starts_with("<@123456789> topvondst") || !content.contains("46 CPU Mark per euro") || !body["flags"].is_null() {
        return Err(format!("verwacht een luid bericht met de score:\n{content}"));
    }
    Ok(())
}

fn check_computer_model_is_no_card(_settings: &Settings) -> Result<(), String> {
    let settings = parse_settings(include_str!("../kaartenjager.example.toml"), Path::new("<voorbeeld>"))
        .map_err(|error| error.to_string())?;
    let table = PriceTable::new(&settings);
    for title in ["Mini PC Dell OptiPlex 3060 Micro i3 8a Gen", "OptiPlex 3080 Micro I5 10 eme gen 8 gb ram"] {
        let listing = computer_listing("92", "vinted", title, "", 120.0);
        if let Some(finding) = table.judge(&listing) {
            if finding.product != "mini-pcs" {
                return Err(format!("\"{title}\" werd {} in {}", finding.matched_as, finding.product));
            }
        }
    }
    let card = computer_listing("93", "marktplaats", "RTX 3060 12GB uit een OptiPlex 3060 Micro", "", 100.0);
    let finding = table.judge(&card).ok_or("de RTX 3060 werd geen vondst")?;
    if finding.product != "videokaarten" {
        return Err(format!("een titel met RTX hoort een kaart te blijven, werd {}", finding.matched_as));
    }
    Ok(())
}

fn check_foreign_accessories_are_no_card(_settings: &Settings) -> Result<(), String> {
    let settings = parse_settings(include_str!("../kaartenjager.example.toml"), Path::new("<voorbeeld>"))
        .map_err(|error| error.to_string())?;
    let table = PriceTable::new(&settings);
    // Echte titels uit een ronde op 24 november 2026.
    let titles = [
        "Adattatore 12v rtx 4080, 4090, 5080, 5090.",
        "Câble Angulaire 180 compatible avec RTX 4090 4080 pour 12vhpwr ezdiy",
        "adaptador ezdiy fab 12vhpwr 180 grados gpu rtx 4080 4090 16 pines angulado",
        "Dell ATI Radeon PCI-E Video Scheda Video HD 3450 102B4030900 Y103D",
        "Châssis de carte graphique NVIDIA rtx 5090",
        "Orologio a tema scheda video RTX 4090",
        "MSI 5090 Cooler",
        "Enfriador para Msi RTX 4090 Slim",
        "CableMod per nvidia 4090",
        "Ventoinha Asus rog strix 3060/70/80",
        "MSI RTX 4090 Gaming X Trio Kühler - Original Cooler - Top Zustand",
        "EKWB  monoblock rtx 4090",
        "lot 4 boîtes vides pc - rtx 4090 suprim + rog thor 1200w",
        "Scatola msi rtx 3060 12gb",
        "Watercooling Eiswolf2 3090ti tuf/strix",
        "Caja de una Asus 3060 12g",
        "RTX 5090 Ohne GPU ship",
        "Caixa Gigabyte Eagle oc ice RTX 5070 Ti 16GB",
        "nvidia tesla v100 16gb sxm2 raffreddamento 4090 pc",
    ];
    for title in titles {
        let listing = computer_listing("94", "vinted", title, "", 20.0);
        if let Some(finding) = table.judge(&listing) {
            return Err(format!("\"{title}\" werd {} in {}", finding.matched_as, finding.product));
        }
    }
    let card = computer_listing("95", "vinted", "Gigabyte RTX 3090 24GB, met originele doos", "", 400.0);
    let finding = table.judge(&card).ok_or("een echte RTX 3090 werd geen vondst")?;
    if finding.matched_as != "RTX 3090" {
        return Err(format!("een echte RTX 3090 werd {}", finding.matched_as));
    }
    for title in [
        "INNO3D iCHILL GeForce RTX 3090 Frostbite – 24GB GDDR6X – Watercooling – Boîte",
        "ASUS Dual GeForce RTX 3060 12GB - Con Scatola Originale",
    ] {
        let real = computer_listing("98", "vinted", title, "", 100.0);
        if table.judge(&real).is_none() {
            return Err(format!("\"{title}\" is een echte kaart en viel weg"));
        }
    }
    let glued = computer_listing("96", "vinted", "Zotac rtx3090 trinity", "", 400.0);
    if table.judge(&glued).map(|finding| finding.matched_as) != Some("RTX 3090".to_string()) {
        return Err("\"rtx3090\" hoort nog steeds een RTX 3090 te zijn".into());
    }
    Ok(())
}

fn check_carat_gold_is_no_crt(_settings: &Settings) -> Result<(), String> {
    let settings = parse_settings(include_str!("../kaartenjager.example.toml"), Path::new("<voorbeeld>"))
        .map_err(|error| error.to_string())?;
    let table = PriceTable::new(&settings);
    let listing = Listing {
        distance_km: Some(20.0),
        ..computer_listing("97", "marktplaats", "Roamer - Zonder minimumprijs - 9 crt Gold - Dames -", "", 112.0)
    };
    match table.judge(&listing) {
        Some(finding) => Err(format!("het horloge werd {}", finding.matched_as)),
        None => Ok(()),
    }
}

fn check_example_crt_excludes(_settings: &Settings) -> Result<(), String> {
    let settings = parse_settings(include_str!("../kaartenjager.example.toml"), Path::new("<voorbeeld>"))
        .map_err(|error| error.to_string())?;
    let table = PriceTable::new(&settings);
    for title in ["Sony Trinitron handleiding", "Zwart-wit CRT-TV"] {
        let listing = Listing {
            distance_km: Some(20.0),
            ..computer_listing("91", "marktplaats", title, "", 6.5)
        };
        if let Some(finding) = table.judge(&listing) {
            return Err(format!("\"{title}\" hoort geen vondst te zijn, werd {}", finding.matched_as));
        }
    }
    let television = Listing {
        distance_km: Some(20.0),
        ..computer_listing("92", "marktplaats", "Sony Trinitron KV-29 crt tv", "", 40.0)
    };
    if table.judge(&television).is_none() {
        return Err("een gewone beeldbuistelevisie hoort nog wel een vondst te zijn".into());
    }
    Ok(())
}

fn check_upgrade_product_color(_settings: &Settings) -> Result<(), String> {
    let (_directory, path) = old_database("schema-6-kleur")?;
    drop(Database::open(&path)?);
    let connection = rusqlite::Connection::open(&path).map_err(|error| error.to_string())?;
    connection
        .query_row("SELECT COUNT(color) FROM product", [], |row| row.get::<_, i64>(0))
        .map_err(|error| format!("product.color ontbreekt na de overgang: {error}"))?;
    Ok(())
}

fn bidding_crt(id: &str, distance_km: Option<f64>, minimum_bid: f64) -> Listing {
    Listing {
        bidding: true,
        ..crt_listing(id, "marktplaats", distance_km, minimum_bid)
    }
}

fn settings_accepting_bids(mut settings: Settings) -> Settings {
    for part in settings.parts.iter_mut() {
        if part.name == "Beeldbuistelevisie" {
            part.accept_bids = true;
        }
    }
    settings
}

/// Op Marktplaats staat bijna elke beeldbuis op "Bieden" of "Bieden vanaf". Die moeten door
/// de lezer komen; een prijssoort die we niet kennen blijft weg.
fn check_marktplaats_bidding(_settings: &Settings) -> Result<(), String> {
    let body = serde_json::json!({ "listings": [
        { "itemId": "m1", "title": "Sony Trinitron", "priceInfo": { "priceType": "FAST_BID", "priceCents": 0 } },
        { "itemId": "m2", "title": "Philips crt", "priceInfo": { "priceType": "MIN_BID", "priceCents": 2500 } },
        { "itemId": "m3", "title": "Grundig crt", "priceInfo": { "priceType": "ON_REQUEST", "priceCents": 0 } },
        { "itemId": "m4", "title": "Loewe crt", "priceInfo": { "priceType": "FIXED", "priceCents": 0 } },
        { "itemId": "m5", "title": "Sharp crt", "priceInfo": { "priceType": "FIXED", "priceCents": 4000 } },
    ]});
    let listings = marktplaats::parse_search(&body);
    let found = |id: &str| listings.iter().find(|listing| listing.listing_id == id);

    match found("m1") {
        Some(listing) if listing.bidding && listing.price_euros == 0.0 => {}
        other => return Err(format!("FAST_BID kwam niet door als bod zonder prijs: {other:?}")),
    }
    match found("m2") {
        Some(listing) if listing.bidding && listing.price_euros == 25.0 => {}
        other => return Err(format!("MIN_BID kwam niet door als bod vanaf 25 euro: {other:?}")),
    }
    if found("m3").is_some() {
        return Err("een onbekende prijssoort kwam toch door".into());
    }
    if found("m4").is_some() {
        return Err("een vaste prijs van 0 kwam toch door".into());
    }
    match found("m5") {
        Some(listing) if !listing.bidding && listing.price_euros == 40.0 => Ok(()),
        other => Err(format!("een gewone vaste prijs kwam verkeerd door: {other:?}")),
    }
}

fn check_sieve_lets_bids_through(settings: &Settings) -> Result<(), String> {
    let sieve = Sieve::new(&settings.filters);
    let mut listing = bidding_crt("80", Some(10.0), 0.0);
    listing.delivery = Delivery::ShippingAvailable;
    if let Err(rejection) = sieve.check(&listing) {
        return Err(format!("een bod zonder prijs werd geweerd: {}", rejection.describe()));
    }
    listing.bidding = false;
    match sieve.check(&listing) {
        Err(Rejection::UnusablePrice) => Ok(()),
        other => Err(format!("een vaste prijs van 0 kwam door de zeef: {other:?}")),
    }
}

fn check_bidding_needs_accept_bids(_settings: &Settings) -> Result<(), String> {
    let without_flag = product_settings()?;
    let with_flag = settings_accepting_bids(product_settings()?);
    let table = PriceTable::new(&with_flag);

    let open_bid = table
        .judge(&bidding_crt("81", Some(20.0), 0.0))
        .ok_or("een bod binnen de afstand werd geen vondst")?;
    if open_bid.level != crate::listing::Level::Deal {
        return Err(format!("een bod werd {} in plaats van goede deal", open_bid.level.name()));
    }
    if !open_bid.reasons.iter().any(|reason| reason == "prijs: bieden") {
        return Err(format!("de reden noemt het bieden niet: {:?}", open_bid.reasons));
    }

    let minimum_bid = table
        .judge(&bidding_crt("82", Some(20.0), 80.0))
        .ok_or("bieden vanaf 80 onder de drempel van 150 werd geen vondst")?;
    if minimum_bid.level != crate::listing::Level::Deal
        || !minimum_bid.reasons.iter().any(|reason| reason == "bieden vanaf €80")
    {
        return Err(format!("bieden vanaf 80 kwam verkeerd door: {:?}", minimum_bid.reasons));
    }
    if table.judge(&bidding_crt("83", Some(20.0), 200.0)).is_some() {
        return Err("bieden vanaf 200, boven de drempel van 150, werd toch een vondst".into());
    }
    if table.judge(&bidding_crt("84", Some(60.0), 0.0)).is_some() {
        return Err("een bod op 60 km, verder dan 45, werd toch een vondst".into());
    }

    if PriceTable::new(&without_flag).judge(&bidding_crt("85", Some(20.0), 0.0)).is_some() {
        return Err("een bod werd een vondst zonder accept_bids op de regel".into());
    }

    for minimum in [0.0, 500.0] {
        let card = Listing {
            title: "RTX 3090 Founders Edition".to_string(),
            ..bidding_crt("86", Some(20.0), minimum)
        };
        if table.judge(&card).is_some() {
            return Err(format!("een videokaart op bieden (vanaf {minimum}) werd een vondst"));
        }
    }
    Ok(())
}

/// Een hercontrole bouwt de advertentie opnieuw op uit de database. Vergeet die het bieden,
/// dan wordt een beeldbuis op bieden een vaste prijs van 0.
fn check_bidding_survives_storage(_settings: &Settings) -> Result<(), String> {
    let settings = settings_accepting_bids(product_settings()?);
    let table = PriceTable::new(&settings);
    let (database, _directory) = scratch_database("bieden-bewaren")?;
    let now = 1_790_000_000;
    let listing = bidding_crt("87", Some(20.0), 0.0);
    store_judged(&database, &table, &listing, now)?;

    let read_back = database.listing(&listing.key()).ok_or("de advertentie is niet terug te lezen")?;
    if !read_back.bidding {
        return Err("na opslaan en teruglezen is het bod een vaste prijs".into());
    }
    let due = database.due_for_recheck(10, 0)?;
    if !due.iter().any(|stored| stored.key() == listing.key() && stored.bidding) {
        return Err("de hercontrolelijst vergat dat het een bod is".into());
    }
    Ok(())
}

/// Discord moet "Bieden" zeggen, niet "€0,00". En een bod van 0 is niet steeds "tien
/// procent lager" dan het vorige bericht, anders meldt hij elke ronde opnieuw.
fn check_bidding_push(_settings: &Settings) -> Result<(), String> {
    let settings = settings_accepting_bids(settings_with_quiet_crt_deals(None)?);
    let table = PriceTable::new(&settings);
    let (database, _directory) = scratch_database("bieden-melden")?;
    let now = 1_790_000_000;
    database.sync_products(&settings, now)?;
    store_judged(&database, &table, &bidding_crt("88", Some(20.0), 0.0), now)?;

    let pushes = crate::hunt::decide_pushes(&database, &settings, now)?;
    let candidate = pushes.first().ok_or("een bod-deal met notify_deals ging niet naar Discord")?;
    let content = crate::discord::payload(candidate, &settings)["content"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if !content.contains("Beeldbuistelevisie: Bieden\n") {
        return Err(format!("het bericht noemt het bieden niet: {content}"));
    }

    database.mark_pushed(&candidate.key, candidate.price_euros, now)?;
    store_judged(&database, &table, &bidding_crt("88", Some(20.0), 0.0), now + 600)?;
    if !crate::hunt::decide_pushes(&database, &settings, now + 600)?.is_empty() {
        return Err("hetzelfde bod ging een tweede keer naar Discord".into());
    }
    Ok(())
}
