const copy = document.querySelector(".primary");
const promptText = document.querySelector("#prompt");
const feedback = document.querySelector('[role="status"]');
let reset;

copy.addEventListener("click", async () => {
	try {
		await navigator.clipboard.writeText(promptText.textContent);
		feedback.textContent = "Copied! Paste into your coding agent.";
	} catch {
		getSelection().selectAllChildren(promptText);
		feedback.textContent = "Text selected. Copy it manually.";
	}
	clearTimeout(reset);
	reset = setTimeout(() => feedback.textContent = "", 3000);
});
copy.hidden = false;
