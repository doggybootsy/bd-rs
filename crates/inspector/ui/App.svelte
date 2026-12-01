<script lang="rust" module>
	use super::tabs::{ConsoleTab, CssTab, ElementsTab, PluginsTab, RuntimeTab, ViewsTab};
	use super::widgets::{Check, IconButton};
	use crate::session::{Session, TABS, Tab, icon};
	use std::path::PathBuf;
</script>

<script lang="rust">
	struct Props {
		discovery: PathBuf,
	}

	let Props { discovery } = $props();

	let session = Session::new(discovery.clone());
	set_context(session.clone());

	session.run();
	session.connect();
</script>

<div class="app">
	<div class="tabstrip" window-control="drag">
		<IconButton icon={icon("pick")} active={session.picking.get()} onclick={move |_| session.toggle_pick()} />
		<div class="sep"></div>
		{#each TABS as (t, name) (name)}
			<text class="tab" class:active={session.tab.get() == t} onclick={move |_| session.set_tab(t)}>{name}</text>
		{/each}
		<div class="spacer"></div>
		<div class="conn">
			<div class="dot" class:on={session.connected.get()}></div>
			<!-- TODO: Make tooltip -->
			<!-- <text class="status">{session.status.get()}</text>
			{#if let Some(i) = session.info.get()}
				<text class="build">Phoenix {i.phoenix_build.as_deref().unwrap_or("?")}</text>
			{/if} -->
		</div>
		<div class="sep"></div>
		<Check label="Auto-refresh" bind:checked={session.auto_refresh} />
		<IconButton icon={icon("refresh")} onclick={move |_| session.connect()} />
		<!-- Windows / Linux: our own window buttons (macOS has its traffic lights) -->
		<div class="win-buttons">
			<text class="win-button" window-control="min">–</text>
			<text class="win-button" window-control="max">□</text>
			<text class="win-button close" window-control="close">✕</text>
		</div>
	</div>
	<div class="body">
		{#if session.tab.get() == Tab::Elements}
			<ElementsTab />
		{:else if session.tab.get() == Tab::Views}
			<ViewsTab />
		{:else if session.tab.get() == Tab::Console}
			<ConsoleTab />
		{:else if session.tab.get() == Tab::Css}
			<CssTab />
		{:else if session.tab.get() == Tab::Plugins}
			<PluginsTab />
		{:else}
			<RuntimeTab />
		{/if}
	</div>
</div>

<style>
	.app {
		display: flex;
		flex-direction: column;
		width: 100%;
		height: 100%;
	}
	.tabstrip {
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 2px;
		/* clear of the traffic lights (measured by the backend); as tall as a native title bar */
		padding: 0px var(--titlebar-inset-right, 6px) 0px var(--titlebar-inset-left, 6px);
		min-height: var(--titlebar-height, 30px);
		background-color: var(--toolbar);
		border-bottom: 1px solid var(--border);
	}
	.sep {
		width: 1px;
		height: 16px;
		margin: 0px 4px;
		background-color: var(--border);
	}
	.tab {
		padding: 7px 10px 6px 10px;
		font-size: 12px;
		color: var(--muted);
		border-bottom: 2px solid transparent;
		border-radius: 4px;
	}
	.tab:hover {
		color: var(--text);
		background-color: var(--hover);
	}
	.tab.active {
		color: var(--text);
		border-bottom-color: var(--accent);
	}
	.spacer {
		flex: 1;
	}
	.conn {
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 6px;
		font-size: 11px;
	}
	.dot {
		width: 7px;
		height: 7px;
		border-radius: 4px;
		background-color: var(--warn);
	}
	.dot.on {
		background-color: var(--ok);
	}
	.status {
		color: var(--muted);
	}
	.build {
		color: var(--muted);
	}
	.win-buttons {
		display: flex;
		flex-direction: row;
		align-self: stretch;
		margin-left: 6px;
	}
	.win-button {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 44px;
		font-size: 12px;
		color: var(--muted);
	}
	.win-button:hover {
		background-color: var(--hover);
		color: var(--text);
	}
	.win-button.close:hover {
		background-color: #c42b1c;
		color: #ffffff;
	}
	@media (platform: macos) {
		.win-buttons {
			display: none;
		}
	}
	.body {
		display: flex;
		flex-direction: column;
		flex: 1;
		min-height: 0px;
	}
</style>
