<script lang="rust">
	struct Props {
		value: String,
		placeholder: Option<String>,
		mono: bool,
	}
	
	let Props { value = $bindable(String::new()), placeholder, mono = false, ..rest } = $props();
</script>

<input 
	class="field" 
	class:mono 
	bind:value={value} 
	placeholder={placeholder.clone().unwrap_or_default()} 
	{...rest} 
/>

<style>
	.field {
		padding: 3px 7px;
		border-radius: 3px;
		border: 1px solid var(--border);
		background-color: var(--field);
		color: var(--text);
		font-size: 12px;
		width: 150px;
	}
	.field:focus {
		border-color: var(--accent);
	}
	.mono {
		font-family: monospace;
		font-size: 11px;
	}
</style>
