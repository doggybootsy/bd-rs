<script lang="rust" module>
	use super::tabs::{AddonsTab, ConsoleTab, CssTab, ElementsTab, RuntimeTab, ViewsTab};
	use super::widgets::{Check, IconButton};
	use crate::session::{Session, TABS, TARGETS, Tab, icon};
	use std::path::PathBuf;
</script>

<script lang="rust">
	struct Props {
		discovery: PathBuf,
	}

	let Props { discovery } = $props();

	let mut showing_popout = $state(false);

	let session = Session::new(discovery.clone());
	set_context(session.clone());

	session.run();
	session.connect();

	let target = $derived({
		let mut value = None;

		for (target, name) in TARGETS {
			if session.target.get() == target {
				value = Some(name);
				break;
			}
		}

		value.unwrap()
	});
</script>

<div class="app">
	<div class="tabstrip" window-control="drag">
		{#if session.renderer.get()}
			<IconButton icon={icon("pick")} active={session.picking.get()} onclick={move |_| session.toggle_pick()} />
			<div class="sep"></div>
		{/if}
		{#each TABS.into_iter().filter(|(t, _)| session.renderer.get() || !matches!(t, Tab::Elements | Tab::Css)) as (t, name) (name)}
			<text class="tab" class:active={session.tab.get() == t} onclick={move |_| session.set_tab(t)}>{name}</text>
		{/each}
		<div class="spacer"></div>
		<!-- <div class="targets">
			{#each TARGETS.into_iter().enumerate() as (n, (t, name)) (name)}
				<div class="target" class:active={session.target.get() == t} onclick={move |_| session.set_target(t)}>
					<div class="live" class:on={session.running.get()[n]}></div>
					<text>{name}</text>
				</div>
			{/each}
		</div> -->
		<div class="connection" onclick={|_| showing_popout.toggle()}>
			<div class="dot" class:on={session.connected.get()}></div>
			<!-- TODO: Make tooltip -->
			<!-- <text class="status">{session.status.get()}</text>
			{#if let Some(i) = session.info.get()}
				<text class="build">Phoenix {i.phoenix_build.as_deref().unwrap_or("?")}</text>
			{/if} -->

			<text>{target}</text>

			{#if showing_popout}
				<div class="connection-popout-shadow"></div>
				<div class="connection-popout">
					<text>Target</text>
					<div class="targets">
						{#each TARGETS.into_iter().enumerate() as (n, (t, name)) (name)}
							<div class="target" class:active={session.target.get() == t} onclick={move |_| session.set_target(t)}>
								<div class="live" class:on={session.running.get()[n]}></div>
								<text>{name}</text>
							</div>
						{/each}
					</div>

					<div class="refresh-state">
						<IconButton icon={icon("refresh")} onclick={move |_| session.connect()} />
						<Check label="Auto-refresh" bind:checked={session.auto_refresh} />
					</div>
				</div>
			{/if}
		</div>
		<!-- <div class="sep"></div> -->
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
		{:else if session.tab.get() == Tab::Addons}
			<AddonsTab />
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
	.targets {
		display: flex;
		flex-direction: row;
		border: 1px solid var(--border);
		border-radius: 5px;
		padding: 1px;
		gap: 1px;
		margin-top: 4px;
	}
	.target {
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 5px;
		padding: 3px 8px;
		border-radius: 4px;
		font-size: 12px;
		color: var(--muted);
	}
	.target:hover {
		color: var(--text);
		background-color: var(--hover);
	}
	.target.active {
		color: var(--accent);
		background-color: var(--accent-bg);
	}
	/* running or not (the connection itself is the dot beside) */
	.live {
		width: 6px;
		height: 6px;
		border-radius: 3px;
		background-color: var(--border);
	}
	.live.on {
		background-color: var(--ok);
	}
	.connection {
		display: flex;
		flex-direction: row;
		justify-content: center;
		align-items: center;
		height: calc(var(--titlebar-height, 30px) * .75);
		padding-left: calc((var(--titlebar-height, 30px) * .75 - 7px) / 2);
		padding-right: calc((var(--titlebar-height, 30px) * .75 - 7px) / 2);
		border-radius: 3px;
		gap: calc((var(--titlebar-height, 30px) * .75 - 7px) / 3);
		position: relative;
	}
	.connection:hover {
		background-color: var(--hover);
	}
	.connection-popout {
		position: absolute;
		right: 0;
		top: 100%;
		margin-top: 8px;
		background: var(--bg);
		width: 100%;
		padding: 8px;
		width: 210px;
		border-radius: 3px;
	}
	.connection-popout-shadow {
		position: fixed;
		left: 0;
		top: 0;
		bottom: 0;
		right: 0;
		background-color: rgba(0, 0, 0, 0.3);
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
	.refresh-state {
		display: flex;
		gap: 8px;
		flex-direction: row;
		margin-top: 4px;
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
