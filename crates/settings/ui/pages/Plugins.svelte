<script lang="rust" module>
	use super::super::widgets::AddonCard;
	use crate::store::{Store, plugin_status};
</script>

<script lang="rust">
	let store = get_context::<Store>().unwrap();
</script>

<div class="page">
	<div class="top">
		<text class="title">Plugins</text>
		<text class="button" onclick={move |_| store.refresh()}>Refresh</text>
	</div>
	{#if !store.plugins_supported()}
		<text class="empty">Plugins don't run on {store.platform()} yet.</text>
	{:else}
		{#each store.addons.get().plugins as p (p.id.clone())}
			<AddonCard name={p.name.clone()} version={p.version.clone()} author={p.author.clone()} description={p.description.clone()} on={p.enabled} status={Some({ let (s, k) = plugin_status(&p); (s.to_string(), k.to_string()) })} onchange={move |v| store.set_plugin(p.id.clone(), v)} />
		{:else}
			<text class="empty">No plugins installed.</text>
		{/each}
	{/if}
</div>

<style>
	.page {
		display: flex;
		flex-direction: column;
		gap: 8px;
	}
	.top {
		display: flex;
		flex-direction: row;
		align-items: center;
		padding-bottom: 8px;
	}
	.title {
		flex: 1;
		color: var(--bd-heading);
		font-size: 20px;
		font-weight: 600;
	}
	.button {
		padding: 6px 14px;
		border-radius: 4px;
		background-color: var(--bd-accent);
		color: #ffffff;
		font-size: 13px;
	}
	.button:hover {
		background-color: var(--bd-accent-hover);
	}
	.empty {
		color: var(--bd-muted);
		padding: 16px 0px;
	}
</style>
