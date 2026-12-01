<script lang="rust">
	struct Props {
		children: Option<Snippet>,
	}
	let Props { children, ..rest } = $props();
</script>

<div class="btn" {...rest}>{#if let Some(c) = children}{@render c()}{/if}</div>
