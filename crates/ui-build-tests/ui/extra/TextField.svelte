<script lang="rust">
	struct Props {
		value: String,
		label: String,
	}
	let Props { label, value = $bindable(String::from("unbound")), ..rest } = $props();
</script>

<div class="field">
	<text class="field-label">{label}</text>
	<input class="field-input" bind:value={value} {...rest} />
	<text class="echo">{format!("{value} ({} chars)", value.len())}</text>
</div>
