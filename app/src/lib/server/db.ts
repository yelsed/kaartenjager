// De gedeelde database. Het Rust-programma schrijft elke ronde, Hermes werkt de wachtrij af,
// en deze app leest en schrijft wat jij aanklikt — alle drie op hetzelfde bestand.
//
// Er is geen ORM en geen migratie aan deze kant: het schema hoort bij het programma, en deze
// app weigert bij een versie die hij niet kent.

import { DatabaseSync } from 'node:sqlite';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { env } from '$env/dynamic/private';
import { PRODUCT_COLORS, productColor } from '$lib/format';

/** Het schema waar deze app op gebouwd is. Zie PRAGMA user_version in het programma. */
const SCHEMA_VERSION = 9;

/** Onder deze fractie van de archiefprijs komt een advertentie terug in de inbox. */
const RETURN_FROM_ARCHIVE_AT = 0.9;

/** Zo lang telt een vondst als nieuw zonder dat je op "alles gezien" drukt. */
const STAYS_NEW_SECONDS = 48 * 3600;

/**
 * Hoe lang stilte mag duren voordat het een storing is. Dit hangt af van hoe vaak de cron
 * draait, en dat weet de app niet — dus geeft het programma het waargenomen gat tussen twee
 * rondes door en rekenen we daar drie keer op. Bij rondes van vijf minuten slaat het alarm
 * dan na een kwartier aan, bij rondes van een uur na drie uur.
 */
const HEARTBEAT_STALE_MULTIPLIER = 3;
const HEARTBEAT_STALE_MINIMUM = 15 * 60;
const HEARTBEAT_STALE_MAXIMUM = 3 * 3600;
/** Zonder waargenomen tempo: de oude vaste drempel. */
const HEARTBEAT_STALE_FALLBACK = 2 * 3600;

const DAY_STARTS_AT = 8;
const DAY_ENDS_AT = 22;

export type Kind = 'card' | 'part' | 'computer' | 'unknown';
export type State = 'inbox' | 'archived' | 'watching';
/**
 * top en ultra: het soort vondst waarvoor je gestoord wilt worden; ultra is een topvondst die
 * ook ver binnen het budget blijft. deal: de rest die de moeite waard is.
 */
export type Level = 'ultra' | 'top' | 'deal';

export type Finding = {
	key: string;
	title: string;
	url: string;
	source: string;
	delivery: string;
	location: string;
	seller: string;
	condition: string;
	photoCount: number;
	description: string;
	matchedAs: string;
	kind: Kind;
	product: string;
	productName: string;
	/** De kleur van het product: gekozen in de app, of die van zijn plaats. */
	productColor: string;
	level: Level;
	needsReview: boolean;
	percentUnderMarket: number | null;
	/** CPU Mark per euro, alleen bij computers met een bekende processor. */
	scorePerEuro: number | null;
	/** De CPU Mark van de herkende processor, alleen bij computers. */
	cpuMark: number | null;
	/** Het werkgeheugen dat de beoordeling las, alleen bij computers. */
	memoryGb: number | null;
	eurosUnderMarket: number | null;
	reasons: string[];
	warnings: string[];
	queueNote: string | null;
	becameAFindAt: number;
	judgedAt: number;
	stillAFind: boolean;
	goneSince: number | null;
	/** sold of removed. Verkocht binnen het uur is iets anders dan een verkoper die zich bedacht. */
	goneReason: string | null;
	/** Wanneer de verkoper hem plaatste, voor zover de bron dat prijsgeeft. */
	postedAt: number | null;
	state: State;
	priceEuros: number;
	askingEuros: number;
	/** Een bod-advertentie: dan is priceEuros het minimumbod, 0 als er geen genoemd is. */
	bidding: boolean;
	priceWhenArchived: number | null;
	isNew: boolean;
	/** Waar de prijs vandaan komt en waar hij nu staat, als er iets veranderd is. */
	priceMove: PriceMove | null;
	review: Review | null;
	/** Het laatst bevestigde levensteken: gezien in de resultaten of nagekeken op zijn pagina. */
	lastAlive: number;
	/** Wat we door de tijd heen zagen. Hiermee is te zien hoe snel een koopje wegging. */
	sightings: Sighting[];
};

export type Sighting = {
	seenAt: number;
	priceEuros: number;
	viewCount: number | null;
	favouriteCount: number | null;
};

export type PriceMove = {
	fromEuros: number;
	toEuros: number;
	days: number;
};

export type Review = {
	id: number;
	requestedAt: number;
	answeredAt: number | null;
	verdict: string | null;
	recommendation: string | null;
	failedReason: string | null;
};

export type SearchTerm = {
	term: string;
	product: string;
	enabled: boolean;
	addedAt: number;
	addedBy: string;
};

export type Product = {
	id: string;
	name: string;
	color: string;
	enabled: boolean;
	/** Zoektermen die aan staan; bij een uitgezet product tellen ze pas mee als hij weer aan gaat. */
	enabledTermCount: number;
	inboxCount: number;
};

export type Heartbeat = {
	lastRoundAt: number | null;
	problems: string[];
	stale: boolean;
	withinDayWindow: boolean;
	/** Hoe lang stilte nog normaal is, afgeleid van het waargenomen tempo. */
	allowedSilence: number;
	lastRoundSeconds: number | null;
	/** De helft van het gat tussen twee rondes; daarboven komt een vondst later binnen dan nodig. */
	roundBudgetSeconds: number | null;
	overBudget: boolean;
};

/**
 * Een probleem met de installatie, niet met de code: het pad klopt niet, de database bestaat
 * nog niet, of het schema is een ander. Zulke fouten mogen wél getoond worden — anders sta je
 * bij het uitrollen naar "Internal Error" te kijken zonder te weten wat je moet doen.
 */
export class ConfigurationError extends Error {}

let connection: DatabaseSync | null = null;

export function databasePath(): string {
	return env.KAARTENJAGER_DB ?? join(homedir(), '.local/share/kaartenjager/kaartenjager.db');
}

/**
 * Eén verbinding voor het hele proces. `busy_timeout` is niet optioneel: zonder die regel
 * geeft een klik die samenvalt met het wegschrijven van een ronde meteen SQLITE_BUSY in
 * plaats van even te wachten.
 */
export function db(): DatabaseSync {
	if (connection) return connection;

	let opened: DatabaseSync;
	try {
		opened = new DatabaseSync(databasePath());
	} catch (error) {
		throw new ConfigurationError(
			`${databasePath()} kon niet geopend worden: ${(error as Error).message}. ` +
				'Klopt KAARTENJAGER_DB, en heeft dit proces leesrechten?'
		);
	}

	opened.exec('PRAGMA busy_timeout = 5000');
	opened.exec('PRAGMA foreign_keys = ON');

	const version = Number(
		(opened.prepare('PRAGMA user_version').get() as { user_version: number }).user_version
	);
	if (version === 0) {
		throw new ConfigurationError(
			`${databasePath()} bestaat nog niet of is leeg. Draai eerst \`kaartenjager run\` — ` +
				'dat maakt de database aan en zet de oude bestanden over.'
		);
	}
	if (version !== SCHEMA_VERSION) {
		throw new ConfigurationError(
			`${databasePath()} heeft schema ${version}, deze app kent ${SCHEMA_VERSION}. ` +
				'Werk het programma of de app bij; half werken op een onbekend schema is erger ' +
				'dan niet werken.'
		);
	}

	connection = opened;
	return connection;
}

export function nowSeconds(): number {
	return Math.floor(Date.now() / 1000);
}

// ------------------------------------------------------------------ app_state

export function readState(name: string): string | null {
	const row = db().prepare('SELECT value FROM app_state WHERE name = ?').get(name) as
		| { value: string }
		| undefined;
	return row?.value ?? null;
}

export function writeState(name: string, value: string): void {
	db()
		.prepare(
			`INSERT INTO app_state (name, value) VALUES (?, ?)
			 ON CONFLICT(name) DO UPDATE SET value = excluded.value`
		)
		.run(name, value);
}

/**
 * De belangrijkste weergave van de hele app. Een wachter die om is ziet er precies zo uit als
 * een markt zonder koopjes, dus dit verschil moet zichtbaar zijn zonder dat iemand eraan denkt
 * om te kijken.
 */
export function heartbeat(): Heartbeat {
	const raw = readState('last_round_at');
	const lastRoundAt = raw === null ? null : Number(raw);
	const hour = new Date().getHours();
	const withinDayWindow = hour >= DAY_STARTS_AT && hour <= DAY_ENDS_AT;

	let problems: string[] = [];
	try {
		problems = JSON.parse(readState('last_round_problems') ?? '[]');
	} catch {
		problems = [];
	}

	const gap = Number(readState('round_gap_seconds') ?? 0);
	const allowed = gap
		? Math.min(
				HEARTBEAT_STALE_MAXIMUM,
				Math.max(HEARTBEAT_STALE_MINIMUM, gap * HEARTBEAT_STALE_MULTIPLIER)
			)
		: HEARTBEAT_STALE_FALLBACK;

	// De nacht telt niet als stilte: om acht uur begint de wachter, en de eerste ronde mag dan
	// net zo lang duren als elke andere.
	const dayStart = new Date();
	dayStart.setHours(DAY_STARTS_AT, 0, 0, 0);
	const silentSince = Math.max(lastRoundAt ?? 0, Math.floor(dayStart.getTime() / 1000));
	const stale = withinDayWindow && (lastRoundAt === null || nowSeconds() - silentSince > allowed);

	const rawSeconds = readState('last_round_seconds');
	const parsedSeconds = rawSeconds === null || rawSeconds === '' ? NaN : Number(rawSeconds);
	const lastRoundSeconds = Number.isFinite(parsedSeconds) ? parsedSeconds : null;
	const roundBudgetSeconds = gap ? Math.round(gap / 2) : null;
	const overBudget =
		lastRoundSeconds !== null && roundBudgetSeconds !== null && lastRoundSeconds > roundBudgetSeconds;

	return {
		lastRoundAt,
		problems,
		stale,
		withinDayWindow,
		allowedSilence: allowed,
		lastRoundSeconds,
		roundBudgetSeconds,
		overBudget
	};
}

// -------------------------------------------------------------------- bezoek

export function lastVisit(): number {
	return Number(readState('last_visit') ?? 0);
}

/** De vorige stand blijft bewaard, zodat één klik terug te draaien is. */
export function markEverythingSeen(): void {
	writeState('previous_visit', String(lastVisit()));
	writeState('last_visit', String(nowSeconds()));
}

export function undoEverythingSeen(): void {
	const previous = readState('previous_visit');
	if (previous !== null) writeState('last_visit', previous);
}

// ------------------------------------------------------------------ vondsten

const FINDING_COLUMNS = `
	f.key, f.matched_as, f.kind, f.product, f.level, pr.name AS product_name, pr.position AS product_position, pr.color AS product_color, f.confidence, f.percent_under_market, f.euros_under_market, f.score_per_euro, f.cpu_mark, f.memory_gb,
	f.reasons, f.warnings, f.queue_note, f.became_a_find_at, f.judged_at, f.still_a_find,
	l.title, l.url, l.source, l.delivery, l.location, l.seller, l.condition, l.photo_count,
	l.description, l.gone_since, l.gone_reason, l.posted_at, l.first_seen, l.last_seen,
	l.last_checked, l.bidding,
	d.state, d.price_when_archived,
	(SELECT price_cents FROM sighting p WHERE p.key = f.key ORDER BY p.seen_at DESC LIMIT 1)
		AS price_cents,
	(SELECT asking_cents FROM sighting p WHERE p.key = f.key ORDER BY p.seen_at DESC LIMIT 1)
		AS asking_cents
`;

type Row = Record<string, string | number | null>;

/** Vondsten met de tabellen die elke weergave nodig heeft. */
const FINDING_TABLES = `
	finding f
	JOIN listing l ON l.key = f.key
	LEFT JOIN decision d ON d.key = f.key
	LEFT JOIN product pr ON pr.id = f.product
`;

function parseList(stored: unknown): string[] {
	if (typeof stored !== 'string') return [];
	try {
		const value = JSON.parse(stored);
		return Array.isArray(value) ? value : [];
	} catch {
		return [];
	}
}

function toFinding(row: Row, visitedAt: number): Finding {
	const key = String(row.key);
	const becameAFindAt = Number(row.became_a_find_at);
	const freshUntil = Math.max(visitedAt, nowSeconds() - STAYS_NEW_SECONDS);

	return {
		key,
		title: String(row.title),
		url: String(row.url),
		source: String(row.source),
		delivery: String(row.delivery),
		location: String(row.location ?? ''),
		seller: String(row.seller ?? ''),
		condition: String(row.condition ?? ''),
		photoCount: Number(row.photo_count ?? 0),
		description: String(row.description ?? ''),
		matchedAs: String(row.matched_as),
		kind: String(row.kind) as Kind,
		product: String(row.product ?? ''),
		productName: String(row.product_name ?? row.product ?? ''),
		productColor: productColor(
			row.product_color === null ? null : String(row.product_color),
			row.product_position === null ? null : Number(row.product_position)
		),
		level: row.level === 'ultra' || row.level === 'top' ? row.level : 'deal',
		needsReview: row.confidence === 'review',
		percentUnderMarket: row.percent_under_market === null ? null : Number(row.percent_under_market),
		scorePerEuro: row.score_per_euro === null ? null : Number(row.score_per_euro),
		cpuMark: row.cpu_mark === null || row.cpu_mark === undefined ? null : Number(row.cpu_mark),
		memoryGb: row.memory_gb === null ? null : Number(row.memory_gb),
		eurosUnderMarket: row.euros_under_market === null ? null : Number(row.euros_under_market),
		reasons: parseList(row.reasons),
		warnings: parseList(row.warnings),
		queueNote: row.queue_note === null ? null : String(row.queue_note),
		becameAFindAt,
		judgedAt: Number(row.judged_at),
		stillAFind: Number(row.still_a_find) === 1,
		goneSince: row.gone_since === null ? null : Number(row.gone_since),
		goneReason: row.gone_reason === null ? null : String(row.gone_reason),
		postedAt: row.posted_at === null ? null : Number(row.posted_at),
		state: String(row.state ?? 'inbox') as State,
		priceEuros: Number(row.price_cents ?? 0) / 100,
		askingEuros: Number(row.asking_cents ?? 0) / 100,
		bidding: Number(row.bidding) === 1,
		priceWhenArchived:
			row.price_when_archived === null ? null : Number(row.price_when_archived) / 100,
		isNew: becameAFindAt > freshUntil,
		priceMove: priceMove(key),
		review: latestReview(key),
		// Gezien in de zoekresultaten óf nagekeken op zijn eigen pagina: allebei bewijzen dat
		// hij op dat moment nog bestond.
		lastAlive: Math.max(Number(row.last_seen ?? 0), Number(row.last_checked ?? 0)),
		sightings: sightings(key)
	};
}

/** De laatste waarnemingen, oudste eerst. Genoeg om te zien hoe het liep, niet meer. */
export function sightings(key: string, limit = 40): Sighting[] {
	const rows = db()
		.prepare(
			`SELECT seen_at, price_cents, view_count, favourite_count FROM sighting
			 WHERE key = ? ORDER BY seen_at DESC LIMIT ?`
		)
		.all(key, limit) as Row[];

	return rows
		.map((row) => ({
			seenAt: Number(row.seen_at),
			priceEuros: Number(row.price_cents) / 100,
			viewCount: row.view_count === null ? null : Number(row.view_count),
			favouriteCount: row.favourite_count === null ? null : Number(row.favourite_count)
		}))
		.reverse();
}

/** De laatste twee prijspunten. Daar draait "gezakt" op, en de terugkeer uit het archief. */
export function priceMove(key: string): PriceMove | null {
	const rows = db()
		.prepare(
			`SELECT seen_at, price_cents FROM sighting WHERE key = ?
			 ORDER BY seen_at DESC LIMIT 2`
		)
		.all(key) as { seen_at: number; price_cents: number }[];

	if (rows.length < 2) return null;
	const [latest, previous] = rows;
	if (latest.price_cents === previous.price_cents) return null;

	return {
		fromEuros: previous.price_cents / 100,
		toEuros: latest.price_cents / 100,
		days: Math.max(1, Math.round((latest.seen_at - previous.seen_at) / 86400))
	};
}

export function latestReview(key: string): Review | null {
	const row = db()
		.prepare(
			`SELECT id, requested_at, answered_at, verdict, recommendation, failed_reason
			 FROM review_request WHERE key = ? ORDER BY id DESC LIMIT 1`
		)
		.get(key) as Row | undefined;
	if (!row) return null;

	return {
		id: Number(row.id),
		requestedAt: Number(row.requested_at),
		answeredAt: row.answered_at === null ? null : Number(row.answered_at),
		verdict: row.verdict === null ? null : String(row.verdict),
		recommendation: row.recommendation === null ? null : String(row.recommendation),
		failedReason: row.failed_reason === null ? null : String(row.failed_reason)
	};
}

function query(
	where: string,
	order: string,
	limit: number,
	offset: number,
	parameters: (string | number)[] = []
): Finding[] {
	const visitedAt = lastVisit();
	const rows = db()
		.prepare(
			`SELECT ${FINDING_COLUMNS}
			 FROM ${FINDING_TABLES}
			 WHERE ${where}
			 ORDER BY ${order}
			 LIMIT ? OFFSET ?`
		)
		.all(...parameters, limit, offset) as Row[];
	return rows.map((row) => toFinding(row, visitedAt));
}

/**
 * De inbox: wat nog leeft en wat je nog niet hebt weggelegd, plus wat uit het archief
 * terugkomt omdat de prijs meer dan tien procent zakte.
 *
 * Die terugkeer is met opzet een leesregel en geen statuswijziging: `decision.state` blijft
 * `archived` tot jij er iets mee doet, zodat de app en de scanner nooit allebei aan dezelfde
 * beslissing schrijven.
 *
 * Een uitgezet product staat er niet in; zijn vondsten blijven bewaard voor als hij terugkomt.
 */
const INBOX_STATE_WHERE = `
	f.still_a_find = 1
	AND l.gone_since IS NULL
	AND (f.product IS NULL OR pr.id IS NOT NULL)
	AND (
	  COALESCE(d.state, 'inbox') = 'inbox'
	  OR (d.state = 'archived'
	      AND d.price_when_archived IS NOT NULL
	      AND (SELECT price_cents FROM sighting p WHERE p.key = f.key
	           ORDER BY p.seen_at DESC LIMIT 1) < d.price_when_archived * ${RETURN_FROM_ARCHIVE_AT})
	)
`;

const INBOX_WHERE = `${INBOX_STATE_WHERE} AND COALESCE(pr.enabled, 1) = 1`;

/** Wat de lijst laat zien. Leeg betekent: niet op filteren. */
export type InboxFilters = {
	minimumPrice: number | null;
	maximumPrice: number | null;
	minimumScorePerEuro: number | null;
	minimumCpuMark: number | null;
	minimumMemoryGb: number | null;
	/** top toont ook ultra: een ultra topvondst is een topvondst. */
	level: 'ultra' | 'top' | null;
};

export const NO_FILTERS: InboxFilters = {
	minimumPrice: null,
	maximumPrice: null,
	minimumScorePerEuro: null,
	minimumCpuMark: null,
	minimumMemoryGb: null,
	level: null
};

const LATEST_PRICE_CENTS = `(SELECT price_cents FROM sighting p WHERE p.key = f.key ORDER BY p.seen_at DESC LIMIT 1)`;

function filterConditions(filters: InboxFilters): { where: string; parameters: number[] } {
	const conditions: string[] = [];
	const parameters: number[] = [];
	if (filters.minimumPrice !== null) {
		conditions.push(`${LATEST_PRICE_CENTS} >= ?`);
		parameters.push(Math.round(filters.minimumPrice * 100));
	}
	if (filters.maximumPrice !== null) {
		conditions.push(`${LATEST_PRICE_CENTS} <= ?`);
		parameters.push(Math.round(filters.maximumPrice * 100));
	}
	if (filters.minimumScorePerEuro !== null) {
		conditions.push('f.score_per_euro >= ?');
		parameters.push(filters.minimumScorePerEuro);
	}
	if (filters.minimumCpuMark !== null) {
		conditions.push('f.cpu_mark >= ?');
		parameters.push(filters.minimumCpuMark);
	}
	if (filters.minimumMemoryGb !== null) {
		conditions.push('f.memory_gb >= ?');
		parameters.push(filters.minimumMemoryGb);
	}
	if (filters.level === 'ultra') conditions.push(`f.level = 'ultra'`);
	if (filters.level === 'top') conditions.push(`f.level IN ('top', 'ultra')`);
	return { where: conditions.map((condition) => ` AND ${condition}`).join(''), parameters };
}

export function inbox(
	limit: number,
	offset: number,
	productId: string | null = null,
	filters: InboxFilters = NO_FILTERS
): Finding[] {
	const filtered = filterConditions(filters);
	if (productId === null) {
		return query(`${INBOX_WHERE}${filtered.where}`, 'f.became_a_find_at DESC', limit, offset, filtered.parameters);
	}
	// Binnen een product met scores (mini-pc's) wint de meeste rekenkracht per euro; zonder
	// scores is dit de gewone volgorde.
	return query(
		`${INBOX_WHERE} AND f.product = ?${filtered.where}`,
		'f.score_per_euro IS NULL, f.score_per_euro DESC, f.became_a_find_at DESC',
		limit,
		offset,
		[productId, ...filtered.parameters]
	);
}

export type ReferenceMachine = { name: string; cpuMark: number };

/** De eigen machine uit de configuratie; het programma zet hem elke ronde klaar. */
export function referenceMachine(): ReferenceMachine | null {
	const stored = readState('reference_machine');
	if (stored === null) return null;
	try {
		const machine = JSON.parse(stored);
		return typeof machine.name === 'string' && typeof machine.cpuMark === 'number' ? machine : null;
	} catch {
		return null;
	}
}

export function watching(limit: number, offset: number): Finding[] {
	return query(`d.state = 'watching'`, 'f.judged_at DESC', limit, offset);
}

/** Weggelegd, verdwenen, of niet langer interessant. De afvoer van de inbox. */
export function archive(limit: number, offset: number): Finding[] {
	return query(
		`(d.state = 'archived' OR l.gone_since IS NOT NULL OR f.still_a_find = 0)`,
		'f.judged_at DESC',
		limit,
		offset
	);
}

export function countInbox(): number {
	const row = db()
		.prepare(
			`SELECT COUNT(*) AS n FROM ${FINDING_TABLES}
			 WHERE f.still_a_find = 1 AND l.gone_since IS NULL
			   AND (f.product IS NULL OR pr.id IS NOT NULL)
			   AND COALESCE(pr.enabled, 1) = 1
			   AND COALESCE(d.state, 'inbox') = 'inbox'
			   AND f.became_a_find_at > ?`
		)
		.get(Math.max(lastVisit(), nowSeconds() - STAYS_NEW_SECONDS)) as { n: number };
	return Number(row.n);
}

export function setState(key: string, state: State): void {
	const price = db()
		.prepare(
			`SELECT price_cents FROM sighting WHERE key = ? ORDER BY seen_at DESC LIMIT 1`
		)
		.get(key) as { price_cents: number } | undefined;

	// De archiefprijs onthouden is het hele punt: zonder die waarde kan een latere daling
	// niet gezien worden, en dan komt de verkoper die na twee weken toegeeft nooit terug.
	db()
		.prepare(
			`INSERT INTO decision (key, state, changed_at, price_when_archived)
			 VALUES (?, ?, ?, ?)
			 ON CONFLICT(key) DO UPDATE SET
			   state = excluded.state,
			   changed_at = excluded.changed_at,
			   price_when_archived = CASE WHEN excluded.state = 'archived'
			                              THEN excluded.price_when_archived
			                              ELSE NULL END`
		)
		.run(key, state, nowSeconds(), state === 'archived' ? (price?.price_cents ?? null) : null);
}

// ------------------------------------------------------------------ wachtrij

/**
 * De knop. De unieke index `review_one_open` houdt tweemaal drukken tegen, dus die fout is
 * hier een bevestiging en geen storing.
 */
export function requestReview(key: string): { id: number; alreadyOpen: boolean } {
	const existing = db()
		.prepare(`SELECT id FROM review_request WHERE key = ? AND answered_at IS NULL`)
		.get(key) as { id: number } | undefined;
	if (existing) return { id: Number(existing.id), alreadyOpen: true };

	db()
		.prepare(`INSERT INTO review_request (key, requested_at) VALUES (?, ?)`)
		.run(key, nowSeconds());
	const created = db()
		.prepare(`SELECT id FROM review_request WHERE key = ? AND answered_at IS NULL`)
		.get(key) as { id: number };
	return { id: Number(created.id), alreadyOpen: false };
}

export function openReviewCount(): number {
	const row = db()
		.prepare('SELECT COUNT(*) AS n FROM review_request WHERE answered_at IS NULL')
		.get() as { n: number };
	return Number(row.n);
}

// ----------------------------------------------------------------- producten

/** Wat er bestaat schrijft het programma uit de configuratie; aan of uit is van de app. */
export function products(): Product[] {
	const rows = db()
		.prepare(
			`SELECT p.id, p.name, p.position, p.color, p.enabled,
			   (SELECT COUNT(*) FROM search_term t WHERE t.product = p.id AND t.enabled = 1)
			     AS enabled_term_count
			 FROM product p ORDER BY p.position, p.id`
		)
		.all() as Row[];
	// Ook bij een uitgezet product: dan zegt het hoeveel er terugkomt als hij weer aan gaat.
	const counts = new Map(
		(
			db()
				.prepare(
					`SELECT f.product AS product, COUNT(*) AS n FROM ${FINDING_TABLES}
					 WHERE ${INBOX_STATE_WHERE} GROUP BY f.product`
				)
				.all() as Row[]
		).map((row) => [String(row.product), Number(row.n)])
	);
	return rows.map((row) => ({
		id: String(row.id),
		name: String(row.name),
		color: productColor(row.color === null ? null : String(row.color), Number(row.position)),
		enabled: Number(row.enabled) === 1,
		enabledTermCount: Number(row.enabled_term_count),
		inboxCount: counts.get(String(row.id)) ?? 0
	}));
}

/** Alles wat de inbox zonder keuze toont, ook vondsten die nog geen product hebben. */
export function inboxTotal(): number {
	const row = db()
		.prepare(`SELECT COUNT(*) AS n FROM ${FINDING_TABLES} WHERE ${INBOX_WHERE}`)
		.get() as { n: number };
	return Number(row.n);
}

/**
 * Aanzetten brengt de zoektermen van het product terug in de ronde, dus de grens geldt hier
 * net zo goed als bij een losse zoekterm.
 */
export function setProductEnabled(id: string, enabled: boolean): string | null {
	const product = db()
		.prepare(
			`SELECT p.enabled,
			   (SELECT COUNT(*) FROM search_term t WHERE t.product = p.id AND t.enabled = 1) AS terms
			 FROM product p WHERE p.id = ?`
		)
		.get(id) as { enabled: number; terms: number } | undefined;
	if (!product) return 'Dat product bestaat niet (meer).';
	if (enabled && Number(product.enabled) === 0) {
		const overTheLimit = tooManyTerms(Number(product.terms));
		if (overTheLimit) return overTheLimit;
	}
	db().prepare('UPDATE product SET enabled = ? WHERE id = ?').run(enabled ? 1 : 0, id);
	return null;
}

/** Alleen een kleur uit het palet; de app toont hem als tekst op een donkere achtergrond. */
export function setProductColor(id: string, color: string): string | null {
	if (!PRODUCT_COLORS.some((choice) => choice.value === color)) return 'Die kleur staat niet in het palet.';
	const result = db().prepare('UPDATE product SET color = ? WHERE id = ?').run(color, id);
	return result.changes === 0 ? 'Dat product bestaat niet (meer).' : null;
}

// ---------------------------------------------------------------- zoektermen

export function searchTerms(): SearchTerm[] {
	const rows = db()
		.prepare(
			`SELECT t.term, COALESCE(t.product, '') AS product, t.enabled, t.added_at, t.added_by
			 FROM search_term t LEFT JOIN product p ON p.id = t.product
			 ORDER BY COALESCE(p.position, 0), t.term`
		)
		.all() as Row[];
	return rows.map((row) => ({
		term: String(row.term),
		product: String(row.product),
		enabled: Number(row.enabled) === 1,
		addedAt: Number(row.added_at),
		addedBy: String(row.added_by)
	}));
}

/**
 * Hoeveel termen er hoogstens aan mogen staan. Het programma schrijft dit weg, want het hangt
 * af van het aantal bronnen en dat staat in TOML — dat de app niet leest.
 */
export function maxEnabledTerms(): number {
	return Number(readState('max_search_terms') ?? 30);
}

export function enabledTermCount(): number {
	const row = db()
		.prepare(
			`SELECT COUNT(*) AS n FROM search_term t LEFT JOIN product p ON p.id = t.product
			 WHERE t.enabled = 1 AND (t.product IS NULL OR p.enabled = 1)`
		)
		.get() as { n: number };
	return Number(row.n);
}

/**
 * De grens valt hier, in het formulier, en niet pas in de ronde. Alleen daar weigeren zou
 * betekenen dat één extra term de wachter elk uur stilletjes laat weigeren.
 */
export function addTerm(term: string, productId: string): string | null {
	const cleaned = term.trim().toLowerCase();
	if (!cleaned) return 'Een lege zoekterm gaat niet.';
	if (cleaned.length > 60) return 'Die zoekterm is onwaarschijnlijk lang.';

	const product = db().prepare('SELECT enabled FROM product WHERE id = ?').get(productId) as
		| { enabled: number }
		| undefined;
	if (!product) return 'Kies een product dat bestaat.';

	const exists = db().prepare('SELECT 1 FROM search_term WHERE term = ?').get(cleaned);
	if (exists) return `"${cleaned}" staat er al.`;

	const overTheLimit = Number(product.enabled) === 1 ? tooManyTerms(1) : null;
	if (overTheLimit) return overTheLimit;

	db()
		.prepare(
			`INSERT INTO search_term (term, kind, enabled, added_at, added_by, product)
			 VALUES (?, 'product', 1, ?, 'app', ?)`
		)
		.run(cleaned, nowSeconds(), productId);
	return null;
}

export function toggleTerm(term: string, enabled: boolean): string | null {
	// Een term van een uitgezet of verdwenen product kost geen verzoeken; die telt niet mee.
	const counts = db()
		.prepare(
			`SELECT t.product IS NULL OR p.enabled = 1 AS counts FROM search_term t
			 LEFT JOIN product p ON p.id = t.product WHERE t.term = ?`
		)
		.get(term) as { counts: number } | undefined;
	if (enabled && Number(counts?.counts ?? 1) === 1) {
		const overTheLimit = tooManyTerms(1);
		if (overTheLimit) return overTheLimit;
	}
	db()
		.prepare('UPDATE search_term SET enabled = ? WHERE term = ?')
		.run(enabled ? 1 : 0, term);
	return null;
}

export function removeTerm(term: string): void {
	db().prepare('DELETE FROM search_term WHERE term = ?').run(term);
}

function tooManyTerms(extra: number): string | null {
	const maximum = maxEnabledTerms();
	if (enabledTermCount() + extra <= maximum) return null;
	return (
		`Dan staan er meer dan ${maximum} zoektermen aan, en dat is te veel voor één ronde. ` +
		'Zet er eerst een uit.'
	);
}
