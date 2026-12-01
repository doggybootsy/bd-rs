<script lang="rust">
	struct Props {
		title: String,
		children: Option<Snippet>,
	}
	let Props { title, children } = $props();
</script>

<div class="panel">
	<text class="panel-title">{title}</text>
	{#if let Some(c) = children}
		<div class="panel-body">{@render c()}</div>
	{:else}
		<text class="empty">empty panel</text>
	{/if}
</div>
