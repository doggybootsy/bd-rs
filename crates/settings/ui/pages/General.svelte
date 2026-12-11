<script lang="rust" module>
	use super::super::widgets::Toggle;
	use crate::store::Store;
</script>

<script lang="rust">
	let store = get_context::<Store>().unwrap();
	let g = $derived(store.general.get());
	let blocked = store.blocking();
</script>

<div class="page">
	<text class="title">General</text>
	<Toggle label="Custom CSS" note="Apply your custom.css. Off keeps it but doesn't apply it." on={g.custom_css} onchange={move |v| store.update_general(|g| g.custom_css = v)} />
	<Toggle label="Developer mode" note="Show what's only useful when working on BetterDiscord or on addons: file locations, runtime details." on={g.developer_mode} onchange={move |v| store.update_general(|g| g.developer_mode = v)} />

	<text class="heading">What BetterDiscord blocks</text>
	{#each blocked as b (b.what.clone())}
		<div class="block">
			<div class="dot" class:on={b.active}></div>
			<div class="col">
				<text class="what">{b.what}</text>
				<text class="how">{b.how}</text>
			</div>
		</div>
	{/each}

	{#if g.developer_mode}
		<text class="heading">Developer</text>
		<div class="kv">
			<text class="k">Platform</text>
			<text class="v">{store.platform()}</text>
		</div>
		<div class="kv">
			<text class="k">Folder</text>
			<text class="v mono">{store.folder()}</text>
		</div>
	{/if}
</div>

<style>
	.page {
		display: flex;
		flex-direction: column;
		gap: 4px;
	}
	.title {
		color: var(--bd-heading);
		font-size: 20px;
		font-weight: 600;
		padding-bottom: 8px;
	}
	.heading {
		color: var(--bd-muted);
		font-size: 12px;
		font-weight: 600;
		padding-top: 24px;
		padding-bottom: 8px;
	}
	.block {
		display: flex;
		flex-direction: row;
		gap: 12px;
		padding: 8px 0px;
	}
	.dot {
		width: 10px;
		height: 10px;
		margin-top: 4px;
		border-radius: 5px;
		background-color: var(--bd-off);
	}
	.dot.on {
		background-color: var(--bd-ok);
	}
	.col {
		display: flex;
		flex-direction: column;
		flex: 1;
		gap: 2px;
	}
	.what {
		color: var(--bd-heading);
	}
	.how {
		color: var(--bd-muted);
		font-size: 13px;
	}
	.kv {
		display: flex;
		flex-direction: row;
		gap: 12px;
		padding: 4px 0px;
	}
	.k {
		width: 80px;
		color: var(--bd-muted);
	}
	.v {
		flex: 1;
	}
	.mono {
		font-family: monospace;
		font-size: 12px;
	}
</style>
