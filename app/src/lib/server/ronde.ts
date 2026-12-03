// Zelf een ronde starten, vanuit de app.
//
// Voor als je niet op de volgende geplande ronde wilt wachten.

import { execFile } from 'node:child_process';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { env } from '$env/dynamic/private';

/** Een ronde duurt met de voorbeeldconfiguratie ruim een minuut. Hierboven gaat er iets mis. */
const MAX_RUN_SECONDS = 600;

export type RoundState = {
	running: boolean;
	startedAt: number | null;
	/** De uitkomst van de laatste ronde die via deze knop liep. */
	lastResult: string | null;
};

// Eén proces, dus een variabele volstaat om te weten of er al iets loopt. Gaat de app
// halverwege onderuit, dan is die kennis weg — vandaar dat MAX_RUN_SECONDS de deur ook
// vanzelf weer opent.
let startedAt: number | null = null;
let lastResult: string | null = null;

function nowSeconds(): number {
	return Math.floor(Date.now() / 1000);
}

function binary(): string {
	return env.KAARTENJAGER_BIN ?? join(homedir(), '.local/bin/kaartenjager');
}

export function roundState(): RoundState {
	if (startedAt !== null && nowSeconds() - startedAt > MAX_RUN_SECONDS) {
		startedAt = null;
		lastResult = 'De ronde duurde te lang en is losgelaten.';
	}
	return { running: startedAt !== null, startedAt, lastResult };
}

/**
 * Start een ronde en wacht er niet op. Een ronde duurt ruim een minuut; daar een
 * formulierpost op laten wachten levert alleen een pagina op die lijkt vast te zitten. De
 * hartslag bovenaan laat vanzelf zien wanneer hij klaar is.
 *
 * Eén tegelijk. Twee rondes naast elkaar leveren niets extra's op en verdubbelen wel het
 * aantal verzoeken aan Vinted en Marktplaats, wat precies de blokkade oplevert die het
 * verzoekbudget moet voorkomen.
 */
export function startRound(): { started: boolean; message: string } {
	const state = roundState();
	if (state.running) {
		return { started: false, message: 'Er loopt al een ronde. Even geduld.' };
	}

	startedAt = nowSeconds();
	lastResult = null;

	execFile(
		binary(),
		['run'],
		{
			timeout: MAX_RUN_SECONDS * 1000,
			maxBuffer: 4 * 1024 * 1024,
			env: { ...process.env, KAARTENJAGER_ROUND_BY_HAND: '1' }
		},
		(error, _stdout, stderr) => {
			startedAt = null;

			if (error) {
				const detail = stderr.trim().split('\n').slice(-3).join(' · ');
				lastResult = `De ronde mislukte: ${detail || error.message}`;
				console.error('kaartenjager run mislukte', error, stderr);
				return;
			}

			lastResult = 'De ronde is klaar. Nieuwe vondsten staan hieronder.';
		}
	);

	return { started: true, message: 'Ronde gestart. Dit duurt ongeveer een minuut.' };
}
