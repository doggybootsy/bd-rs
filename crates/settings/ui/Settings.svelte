<script lang="rust" module>
	use super::pages::{CustomCss, General, Plugins, Themes};
	use crate::store::{BackendRef, PAGES, Page, Store};
</script>

<script lang="rust">
	struct Props {
		backend: BackendRef,
	}

	let Props { backend } = $props();
	let store = Store::new(backend.clone());
	set_context(store.clone());
</script>

<div class="bd-settings">
	<div class="sidebar">
		<text class="brand">BetterDiscord</text>
		{#each PAGES as (p, name) (name)}
			<text class="nav" class:active={store.page.get() == p} onclick={move |_| store.page.set(p)}>{name}</text>
		{/each}
	</div>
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

<style>
	/* (fills what it's shown in: a window, or the host in Discord) */
	.bd-settings {
		display: flex;
		flex-direction: row;
		width: 100%;
		height: 100%;
		min-height: 0px;
	}
	.sidebar {
		display: flex;
		flex-direction: column;
		gap: 2px;
		width: 200px;
		padding: 24px 8px;
		background-color: var(--bd-sidebar);
	}
	.brand {
		color: var(--bd-muted);
		font-size: 12px;
		font-weight: 700;
		padding: 0px 10px 8px 10px;
	}
	.nav {
		padding: 6px 10px;
		border-radius: 4px;
		color: var(--bd-muted);
		font-size: 15px;
	}
	.nav:hover {
		background-color: var(--bd-hover);
		color: var(--bd-text);
	}
	.nav.active {
		background-color: var(--bd-selected);
		color: var(--bd-heading);
	}
	.content {
		display: flex;
		flex-direction: column;
		flex: 1;
		gap: 12px;
		padding: 24px 32px;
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

	/* phones: the pages as a row of tabs on top */
	@media (max-width: 600px) {
		.bd-settings {
			flex-direction: column;
		}
		.sidebar {
			flex-direction: row;
			width: auto;
			padding: 8px;
			overflow: scroll;
		}
		.brand {
			display: none;
		}
		.content {
			padding: 16px;
		}
	}
</style>
