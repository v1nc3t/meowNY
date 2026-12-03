// The site's one script: shows the copy button on each command and copies the command on a click. Without it (or without
// a clipboard) the buttons stay hidden; a click on the install line still selects all of it.
const reset = new WeakMap()

function say(button, text) {
  button.textContent = text
  clearTimeout(reset.get(button))
  reset.set(button, setTimeout(() => (button.textContent = 'copy'), 1500))
}

if (navigator.clipboard) {
  for (const button of document.querySelectorAll('button.copy[data-copy]')) {
    button.hidden = false
    button.addEventListener('click', () =>
      navigator.clipboard.writeText(button.dataset.copy).then(
        () => say(button, 'copied'),
        () => say(button, 'failed'),
      ),
    )
  }
}
