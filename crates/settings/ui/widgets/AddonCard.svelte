<script lang="rust" module>
	use super::Toggle;
</script>

<script lang="rust">
	struct Props {
		name: String,
		version: String,
		author: String,
		description: String,
		on: bool,
		onchange: Callback<bool>,
		/// (text, class: ok | off | err)
		status: Option<(String, String)>,
		errors: Vec<String>,
	}

	let Props { name, version, author, description, on, onchange, status = None, errors = vec![] } = $props();
	let byline = $derived(match (version.is_empty(), author.is_empty()) {
		(false, false) => format!("v{version} by {author}"),
		(false, true) => format!("v{version}"),
		(true, false) => format!("by {author}"),
		(true, true) => String::new(),
	});
</script>

<div class="card" class:off={!on}>
	<Toggle label={name.clone()} note={byline.clone()} on={on} onchange={onchange.clone()} />
	{#if !description.is_empty()}
		<text class="desc">{description}</text>
	{/if}
	{#if let Some((text, kind)) = status.clone()}
		<text class="status {kind}">● {text}</text>
	{/if}
	{#each errors as e (e.clone())}
		<text class="err">{e}</text>
	{/each}
</div>

<style>
	.card {
		display: flex;
		flex-direction: column;
		gap: 6px;
		padding: 0px 16px 12px 16px;
		border-radius: 8px;
		background-color: var(--bd-card);
		border: 1px solid var(--bd-border);
	}
	.card:hover {
		background-color: var(--bd-card-hover);
	}
	.desc {
		color: var(--bd-text);
		font-size: 13px;
	}
	.status {
		font-size: 12px;
		color: var(--bd-muted);
	}
	.status.ok {
		color: var(--bd-ok);
	}
	.status.err,
	.err {
		color: var(--bd-err);
		font-size: 12px;
	}
</style>
