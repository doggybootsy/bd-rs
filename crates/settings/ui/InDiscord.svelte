<script lang="rust" module>
	use super::pages::{CustomCss, General, Plugins, Themes};
	use crate::store::{BackendRef, PAGES, Page, Store};
	use crate::Placement;
	use bd_ui::State;

	/// `r` (window px) as an absolutely placed box's CSS
	fn at(r: [f32; 4]) -> String {
		format!("left: {}px; top: {}px; width: {}px; height: {}px;", r[0], r[1], r[2], r[3])
	}
</script>

<script lang="rust">
	struct Props {
		backend: BackendRef,
		/// where Discord's settings leave room for BetterDiscord (the
		/// platform sets it as Discord draws)
		place: State<Placement>,
		/// a BetterDiscord page is showing (in place of Discord's)
		open: State<bool>,
	}

	let Props { backend, place, open } = $props();
	let store = Store::new(backend.clone());
	set_context(store.clone());
</script>

<div class="bd-in-discord bd-vars">
	{#if let Some(side) = place.get().sidebar}
		<div class="clip" style={at(side)}>
			<div class="section" style={format!("top: {}px;", place.get().section_top)}>
				<text class="heading">BetterDiscord</text>
				{#each PAGES as (p, name) (name)}
					<div
						class="row"
						class:active={open.get() && store.page.get() == p}
						onclick={move |_| {
							store.page.set(p);
							open.set(true);
						}}
					>
						<text class="label">{name}</text>
					</div>
				{/each}
				<div class="divider"></div>
			</div>
		</div>
	{/if}
	{#if let Some(r) = place.get().page.filter(|_| open.get())}
		<div class="bd-settings page" style={at(r)}>
			<div class="content">
				{#if let Some(e) = store.error.get()}
					<text class="error" onclick={move |_| store.error.set(None)}>{e}</text>
				{/if}
				{#if store.page.get() == Page::General}
					<General />
				{:else if store.page.get() == Page::Plugins}
					<Plugins />
				{:else if store.page.get() == Page::Themes}
					<Themes />
				{:else}
					<CustomCss />
				{/if}
			</div>
		</div>
	{/if}
</div>

<style>
	/* (the whole window; only the boxes in it are drawn and take input) */
	.bd-in-discord {
		position: relative;
		width: 100%;
		height: 100%;
	}
	.clip {
		position: absolute;
		overflow: hidden;
	}
	/* Discord's own sidebar rows: 36px tall, 40px apart, 8px in */
	.section {
		position: absolute;
		left: 4px;
		right: 12px;
		display: flex;
		flex-direction: column;
		gap: 4px;
	}
	.heading {
		color: var(--bd-muted);
		font-size: 12px;
		font-weight: 700;
		padding: 0px 10px 4px 10px;
	}
	.row {
		display: flex;
		flex-direction: row;
		align-items: center;
		height: 36px;
		padding: 0px 10px;
		border-radius: 8px;
	}
	.label {
		color: var(--bd-muted);
		font-size: 16px;
		font-weight: 500;
	}
	.row:hover {
		background-color: var(--bd-hover);
	}
	.row:hover .label {
		color: var(--bd-text);
	}
	.row.active {
		background-color: var(--bd-selected);
	}
	.row.active .label {
		color: var(--bd-heading);
	}
	.divider {
		height: 1px;
		margin: 8px 10px 4px 10px;
		background-color: var(--bd-border);
	}
	.page {
		position: absolute;
		display: flex;
		flex-direction: column;
		background-color: var(--bd-bg);
	}
	.content {
		display: flex;
		flex-direction: column;
		flex: 1;
		gap: 12px;
		padding: 24px 40px;
		overflow: scroll;
		min-height: 0px;
	}
	.error {
		padding: 8px 12px;
		border-radius: 4px;
		border: 1px solid var(--bd-err);
		color: var(--bd-err);
		font-size: 13px;
	}
</style>
