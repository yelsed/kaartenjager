<script lang="ts">
	import { enhance } from '$app/forms';
	import type { SubmitFunction } from '@sveltejs/kit';
	import type { Finding } from '$lib/server/db';
	import {
		money,
		askingPrice,
		roundMoney,
		percent,
		wholeNumber,
		ago,
		duration,
		stamp,
		sourceName,
		deliveryName
	} from '$lib/format';
	import ProductLabel from '$lib/ProductLabel.svelte';
	import { reviewCopy } from '$lib/review-copy';

	let { vondst, toon = 'inbox' }: { vondst: Finding; toon?: 'inbox' | 'volglijst' | 'archief' } =
		$props();

	let uitgeklapt = $state(false);
	let beoordelingBezig = $state(false);
	let beoordelingsFout = $state('');

	type Beoordelingsresultaat = { message: string };
	const verstuurBeoordeling: SubmitFunction<Beoordelingsresultaat, Beoordelingsresultaat> = ({ cancel }) => {
		if (beoordelingBezig) return cancel();
		beoordelingBezig = true;
		beoordelingsFout = '';

		return async ({ result, update }) => {
			try {
				if (result.type === 'failure') {
					beoordelingsFout = result.data?.message ?? reviewCopy.retry;
				} else if (result.type === 'error') {
					beoordelingsFout = reviewCopy.retry;
				} else {
					await update();
				}
			} finally {
				beoordelingBezig = false;
			}
		};
	};

	// Drie regels in de lijst: wat, hoeveel, waarom. Al het andere zit achter het uitklappen —
	// dat is het verschil met Discord, waar alles altijd openstond.
	const kenmerken = $derived(
		[
			vondst.condition,
			vondst.location,
			deliveryName(vondst.delivery),
			sourceName(vondst.source)
		].filter(Boolean)
	);

	// Hoe lang de advertentie te koop stond. Vanaf het plaatsen als de bron dat prijsgeeft,
	// anders vanaf het moment dat wij hem zagen — en dat is een ondergrens, geen exacte duur.
	const beginpunt = $derived(vondst.postedAt ?? vondst.becameAFindAt);
	const eindpunt = $derived(vondst.goneSince ?? vondst.lastAlive);
	const standtijd = $derived(Math.max(0, eindpunt - beginpunt));

	// De belangstelling van de eerste tot de laatste waarneming.
	// Vinted stuurt view_count wel mee, maar in zoekresultaten staat hij altijd op nul. Een
	// kolom met alleen nullen is ruis, dus die tonen we pas als er echt iets in staat.
	const kijkers = $derived(vondst.sightings.filter((s) => (s.viewCount ?? 0) > 0));
	const favorieten = $derived(vondst.sightings.filter((s) => s.favouriteCount !== null));

	// Het programma schrijft deze waarschuwing bij een onderdeel zonder afstand (Vinted). Hij
	// moet zichtbaar zijn zonder uitklappen: de beeldbuis kan net zo goed in Groningen staan.
	const distanceUnknown = $derived(
		vondst.warnings.some((warning) => warning.startsWith('afstand onbekend'))
	);

	const terugUitArchief = $derived(
		vondst.state === 'archived' &&
			vondst.priceWhenArchived !== null &&
			vondst.priceEuros < vondst.priceWhenArchived * 0.9
	);
</script>

<article class:top={vondst.level === 'top'} class:ultra={vondst.level === 'ultra'}>
	<header>
		<div class="bovenregel">
			{#if vondst.productName}
				<ProductLabel name={vondst.productName} color={vondst.productColor} filled />
			{/if}
			<span class="prijs">{askingPrice(vondst.priceEuros, vondst.bidding)}</span>
		</div>
		<!-- De link dekt met zijn ::after de hele kaart, zodat een tik op de kaart de advertentie
		     opent; de knoppen liggen erboven en blijven gewoon knoppen. -->
		<h3>
			<a class="kaartlink" href={vondst.url} target="_blank" rel="noreferrer noopener">
				{vondst.matchedAs}<span class="pijl" aria-hidden="true">↗</span>
			</a>
		</h3>
		<p class="titel">{vondst.title}</p>
		<p class="kenmerken">{kenmerken.join(' · ')}</p>
		<div class="merken">
			{#if vondst.isNew}<span class="merk nieuw-merk">nieuw</span>{/if}
			{#if vondst.level === 'ultra'}<span class="merk ultra-merk">ultra topvondst</span>
			{:else if vondst.level === 'top'}<span class="merk top-merk">topvondst</span>{/if}
			{#if distanceUnknown}<span class="merk uitzoeken">afstand onbekend</span>{/if}
			{#if vondst.needsReview}<span class="merk uitzoeken">uitzoeken</span>{/if}
			{#if vondst.cpuMark !== null}
				<span class="merk">CPU Mark {wholeNumber(vondst.cpuMark)}</span>
			{/if}
			{#if vondst.scorePerEuro !== null}
				<span class="merk">{Math.round(vondst.scorePerEuro)} CPU Mark per euro</span>
			{/if}
			{#if vondst.percentUnderMarket !== null && vondst.percentUnderMarket > 0}
				<span class="merk">{percent(vondst.percentUnderMarket)} onder de markt</span>
			{/if}
			{#if vondst.goneSince}
				<!-- Verkocht is iets anders dan weggehaald: het eerste zegt dat iemand anders
				     hem zag, het tweede dat de verkoper zich bedacht. -->
				<span class="merk weg">
					{vondst.goneReason === 'sold' ? 'verkocht' : 'weggehaald'}
					{ago(vondst.goneSince)}
				</span>
			{/if}
			{#if !vondst.stillAFind}<span class="merk weg">niet langer interessant</span>{/if}
		</div>
	</header>

	{#if terugUitArchief && vondst.priceWhenArchived !== null}
		<p class="terug">
			Was gearchiveerd op {roundMoney(vondst.priceWhenArchived)}, staat nu op
			{roundMoney(vondst.priceEuros)}.
		</p>
	{:else if vondst.priceMove}
		<p class="beweging">
			{roundMoney(vondst.priceMove.fromEuros)} → {roundMoney(vondst.priceMove.toEuros)} in
			{vondst.priceMove.days === 1 ? 'een dag' : `${vondst.priceMove.days} dagen`}
		</p>
	{/if}

	{#if vondst.queueNote}
		<p class="notitie">{vondst.queueNote}</p>
	{/if}

	{#if vondst.review?.answeredAt && vondst.review.verdict}
		<div class="oordeel" data-aanbeveling={vondst.review.recommendation}>
			<strong>{reviewCopy.verdict} {vondst.review.recommendation}</strong>
			<p>{vondst.review.verdict}</p>
		</div>
	{:else if vondst.review?.failedReason}
		<div class="oordeel mislukt">
			<strong>{reviewCopy.failed}</strong>
			<p>{vondst.review.failedReason}</p>
		</div>
	{:else if vondst.review && !vondst.review.answeredAt}
		<p class="wacht">{reviewCopy.pendingSince(ago(vondst.review.requestedAt))}</p>
	{/if}

	{#if uitgeklapt}
		<div class="dossier">
			{#if vondst.reasons.length > 0}
				<h4>Waarom interessant</h4>
				<ul>
					{#each vondst.reasons as reden (reden)}<li>{reden}</li>{/each}
				</ul>
			{/if}
			{#if vondst.warnings.length > 0}
				<h4>Let op</h4>
				<ul class="let-op">
					{#each vondst.warnings as waarschuwing (waarschuwing)}<li>{waarschuwing}</li>{/each}
				</ul>
			{/if}
			{#if vondst.description}
				<h4>De verkoper schrijft</h4>
				<p class="beschrijving">{vondst.description}</p>
			{/if}
			<h4>Hoe het verliep</h4>
			<dl class="tijdlijn">
				{#if vondst.postedAt}
					<dt>Geplaatst</dt>
					<dd>{stamp(vondst.postedAt)}</dd>
				{/if}
				<dt>Gevonden</dt>
				<dd>
					{stamp(vondst.becameAFindAt)}
					{#if vondst.postedAt}
						<span class="na">{duration(vondst.becameAFindAt - vondst.postedAt)} na plaatsen</span>
					{/if}
				</dd>
				{#if vondst.goneSince}
					<dt>{vondst.goneReason === 'sold' ? 'Verkocht' : 'Weggehaald'}</dt>
					<dd>{stamp(vondst.goneSince)}</dd>
				{:else}
					<dt>Laatst gezien</dt>
					<dd>{stamp(vondst.lastAlive)}</dd>
				{/if}
				<dt>{vondst.goneSince ? 'Stond online' : 'Staat er nu'}</dt>
				<dd>
					{duration(standtijd)}
					{#if !vondst.postedAt}<span class="na">minstens — plaatsingstijd onbekend</span>{/if}
				</dd>
			</dl>

			{#if kijkers.length > 1 || favorieten.length > 1}
				<h4>Belangstelling</h4>
				<ul class="belangstelling">
					{#each vondst.sightings as waarneming (waarneming.seenAt)}
						<li>
							<span class="tijd">{stamp(waarneming.seenAt)}</span>
							<span>{money(waarneming.priceEuros)}</span>
							{#if (waarneming.viewCount ?? 0) > 0}
								<span>{waarneming.viewCount} keer bekeken</span>
							{/if}
							{#if waarneming.favouriteCount !== null}
								<span>{waarneming.favouriteCount}× bewaard</span>
							{/if}
						</li>
					{/each}
				</ul>
			{/if}

			<p class="klein">
				{vondst.photoCount}
				{vondst.photoCount === 1 ? "foto" : "foto's"}
				{#if vondst.seller} · verkoper {vondst.seller}{/if}
			</p>
		</div>
	{/if}

	{#if beoordelingsFout}
		<p class="oordeel mislukt" role="alert">
			<strong>{reviewCopy.notSaved}</strong> {beoordelingsFout}
		</p>
	{/if}

	<div class="knoppen">
		{#if toon !== 'archief'}
			<form method="POST" action="?/archiveren" use:enhance>
				<input type="hidden" name="key" value={vondst.key} />
				<button>archiveren</button>
			</form>
		{/if}
		{#if toon !== 'volglijst'}
			<form method="POST" action="?/volgen" use:enhance>
				<input type="hidden" name="key" value={vondst.key} />
				<button>volgen</button>
			</form>
		{/if}
		{#if toon !== 'inbox'}
			<form method="POST" action="?/terug" use:enhance>
				<input type="hidden" name="key" value={vondst.key} />
				<button>terug naar inbox</button>
			</form>
		{/if}
		{#if !vondst.review || vondst.review.answeredAt}
			<form method="POST" action="?/beoordelingKlaarzetten" use:enhance={verstuurBeoordeling}>
				<input type="hidden" name="key" value={vondst.key} />
				<button class:uitgelicht={vondst.needsReview} disabled={beoordelingBezig}>
					{beoordelingBezig ? reviewCopy.busy : reviewCopy.start}
				</button>
			</form>
		{/if}
		<button type="button" aria-expanded={uitgeklapt} onclick={() => (uitgeklapt = !uitgeklapt)}>
			{uitgeklapt ? 'inklappen' : 'uitklappen'}
		</button>
	</div>
</article>

<style>
	article {
		position: relative;
		border: 1px solid var(--rand);
		border-radius: 12px;
		padding: 1rem;
		margin-bottom: 0.9rem;
		background: var(--vlak);
		transition: border-color 120ms ease-out;
	}

	article:has(.kaartlink:hover) {
		border-color: #3d4653;
	}

	.bovenregel {
		display: flex;
		justify-content: space-between;
		align-items: baseline;
		gap: 1rem;
		font-size: 0.85rem;
	}

	.prijs {
		font-size: 1.15rem;
		font-variant-numeric: tabular-nums;
		font-weight: 650;
		white-space: nowrap;
		color: var(--tekst);
	}

	article.top .prijs {
		color: var(--accent);
	}

	article.ultra .prijs {
		color: var(--ultra);
	}

	h3 {
		margin: 0.2rem 0 0;
		font-size: 1.05rem;
		line-height: 1.3;
	}

	.kaartlink {
		color: var(--tekst);
		text-decoration: none;
	}

	.kaartlink::after {
		content: '';
		position: absolute;
		inset: 0;
		border-radius: 12px;
	}

	.kaartlink:focus-visible {
		outline: none;
	}

	.kaartlink:focus-visible::after {
		outline: 2px solid var(--accent);
		outline-offset: 2px;
	}

	.pijl {
		margin-left: 0.35rem;
		color: var(--gedempt);
		font-weight: 400;
	}

	.titel {
		margin: 0.3rem 0 0;
		font-size: 0.95rem;
		overflow-wrap: anywhere;
	}

	.merken {
		display: flex;
		flex-wrap: wrap;
		gap: 0.35rem;
		margin-top: 0.6rem;
	}

	.merken:empty {
		display: none;
	}

	.merk {
		font-size: 0.75rem;
		padding: 0.1rem 0.5rem;
		border-radius: 999px;
		border: 1px solid var(--rand);
		color: var(--gedempt);
	}

	.merk.nieuw-merk {
		border-color: var(--accent);
		color: var(--accent);
	}

	.merk.top-merk {
		border-color: var(--accent);
		background: var(--accent);
		color: #10231b;
		font-weight: 600;
	}

	.merk.ultra-merk {
		border-color: var(--ultra);
		background: var(--ultra);
		color: #2a2108;
		font-weight: 600;
	}

	.merk.uitzoeken {
		border-color: var(--let-op);
		color: var(--let-op);
	}

	.merk.weg {
		border-color: var(--alarm);
		color: var(--alarm);
	}

	.kenmerken {
		margin: 0.15rem 0 0;
		color: var(--gedempt);
		font-size: 0.85rem;
	}

	.terug {
		margin: 0.5rem 0 0;
		color: var(--accent);
		font-size: 0.9rem;
	}

	.beweging,
	.wacht {
		margin: 0.5rem 0 0;
		color: var(--gedempt);
		font-size: 0.9rem;
		font-variant-numeric: tabular-nums;
	}

	.notitie {
		margin: 0.5rem 0 0;
		color: var(--let-op);
		font-size: 0.9rem;
	}

	.oordeel {
		--oordeel-kleur: var(--gedempt);
		margin-top: 0.75rem;
		padding: 0.6rem 0.8rem;
		border-radius: 8px;
		border: 1px solid color-mix(in srgb, var(--oordeel-kleur) 45%, transparent);
		background: color-mix(in srgb, var(--oordeel-kleur) 8%, var(--vlak));
		font-size: 0.9rem;
	}

	.oordeel strong {
		color: var(--oordeel-kleur);
	}

	.oordeel[data-aanbeveling='kijken'] {
		--oordeel-kleur: var(--accent);
	}

	.oordeel[data-aanbeveling='oplichterij'],
	.oordeel.mislukt {
		--oordeel-kleur: var(--alarm);
	}

	.oordeel p {
		margin: 0.35rem 0 0;
		white-space: pre-wrap;
	}

	.dossier,
	.knoppen,
	.oordeel,
	.notitie,
	.terug {
		position: relative;
		z-index: 1;
	}

	.dossier {
		margin-top: 0.9rem;
		padding-top: 0.9rem;
		border-top: 1px solid var(--rand);
		font-size: 0.9rem;
	}

	.dossier h4 {
		margin: 0.8rem 0 0.3rem;
		font-size: 0.75rem;
		letter-spacing: 0.08em;
		text-transform: uppercase;
		color: var(--gedempt);
	}

	.dossier h4:first-child {
		margin-top: 0;
	}

	.dossier ul {
		margin: 0;
		padding-left: 1.1rem;
	}

	.dossier ul.let-op {
		color: var(--let-op);
	}

	.beschrijving {
		margin: 0;
		white-space: pre-wrap;
		color: var(--gedempt);
	}

	.klein {
		margin: 0.8rem 0 0;
		color: var(--gedempt);
		font-size: 0.8rem;
	}

	.tijdlijn {
		display: grid;
		grid-template-columns: auto 1fr;
		gap: 0.15rem 0.9rem;
		margin: 0;
	}

	.tijdlijn dt {
		color: var(--gedempt);
	}

	.tijdlijn dd {
		margin: 0;
		font-variant-numeric: tabular-nums;
	}

	.na {
		color: var(--gedempt);
		margin-left: 0.4rem;
	}

	.belangstelling {
		list-style: none;
		margin: 0;
		padding: 0;
		font-variant-numeric: tabular-nums;
	}

	.belangstelling li {
		display: flex;
		flex-wrap: wrap;
		gap: 0.9rem;
		padding: 0.15rem 0;
		border-bottom: 1px solid var(--rand);
	}

	.belangstelling li:last-child {
		border-bottom: none;
	}

	.belangstelling .tijd {
		color: var(--gedempt);
		min-width: 8.5rem;
	}

	.knoppen {
		display: flex;
		flex-wrap: wrap;
		gap: 0.4rem;
		margin-top: 0.9rem;
	}

	.knoppen button {
		min-height: 2.5rem;
		font-size: 0.9rem;
	}

	.knoppen form {
		margin: 0;
	}

	button.uitgelicht {
		border-color: var(--let-op);
		color: var(--let-op);
	}

</style>
