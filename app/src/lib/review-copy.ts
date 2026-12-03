export const reviewCopy = {
	start: 'zet klaar voor beoordeling',
	busy: 'bezig met klaarzetten…',
	notSaved: 'Niet klaargezet.',
	retry: 'Ververs de pagina en probeer het opnieuw.',
	unknown: 'Deze advertentie is niet meer beschikbaar.',
	queued: 'De advertentie staat klaar voor handmatige beoordeling.',
	alreadyQueued: 'Deze advertentie stond al klaar voor beoordeling.',
	verdict: 'Beoordeling:',
	failed: 'Beoordeling mislukt',
	pendingSince: (ago: string) => `Staat klaar voor handmatige beoordeling (${ago}).`,
	pendingCount: (count: number) =>
		count === 1
			? 'Eén advertentie staat klaar voor beoordeling.'
			: `${count} advertenties staan klaar voor beoordeling.`
};
