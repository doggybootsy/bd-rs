<script lang="rust">
	struct Props {
		label: String,
		selected: bool,
		onpick: Callback<()>,
	}
	let Props { label, selected = false, onpick } = $props();
</script>

<div class="row" class:selected onclick={|_| onpick.call(())}>{label}</div>
