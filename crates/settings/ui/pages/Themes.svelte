<script lang="rust" module>
	use super::super::widgets::AddonCard;
	use crate::store::Store;
</script>

<script lang="rust">
	let store = get_context::<Store>().unwrap();
</script>

<div class="page">
	<div class="top">
		<text class="title">Themes</text>
		<text class="button" onclick={move |_| store.refresh()}>Refresh</text>
	</div>
	{#each store.addons.get().themes as t (t.file.clone())}
		<AddonCard name={if t.name.is_empty() { t.file.clone() } else { t.name.clone() }} version={t.version.clone()} author={t.author.clone()} description={t.description.clone()} on={t.enabled} errors={t.errors.clone()} onchange={move |v| store.set_theme(t.file.clone(), v)} />
	{:else}
		<text class="empty">No themes yet. Put .theme.css files in {store.addons.get().themes_dir}</text>
	{/each}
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
