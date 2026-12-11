<script lang="rust" module>
	use crate::store::{Store, diagnostics};
</script>

<script lang="rust">
	let store = get_context::<Store>().unwrap();
	let marks = $derived(diagnostics(&store.css_errors.get()));
	// (saved and applied as it's typed)
	$effect(move || {
		let _ = store.css.get();
		store.apply_css();
	});
</script>

<div class="page">
	<text class="title">Custom CSS</text>
	{#if !store.general.get().custom_css}
		<text class="note">Custom CSS is off (General). What you write here is kept but not applied.</text>
	{/if}
	<input class="editor" multiline lang="css" line-numbers placeholder="/* your CSS */" diagnostics={marks.clone()} bind:value={store.css} />
	{#each store.css_errors.get() as e, i (i)}
		<text class="err">{e}</text>
	{/each}
</div>

<style>
	.page {
		display: flex;
		flex-direction: column;
		flex: 1;
		gap: 8px;
		min-height: 0px;
	}
	.title {
		color: var(--bd-heading);
		font-size: 20px;
		font-weight: 600;
		padding-bottom: 8px;
	}
	.note {
		color: var(--bd-warn);
		font-size: 13px;
	}
	.editor {
		flex: 1;
		min-height: 300px;
		border-radius: 6px;
		border: 1px solid var(--bd-border);
		background-color: var(--bd-field);
		font-family: monospace;
		font-size: 13px;
	}
	.err {
		color: var(--bd-err);
		font-size: 12px;
	}
</style>
