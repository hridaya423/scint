const select = document.getElementById('result-select')
const trigger = document.getElementById('result-button')
const menu = document.getElementById('result-menu')
const tabs = [...menu.querySelectorAll('[role=tab]')]
const groups = [...menu.querySelectorAll('[role=tabpanel]')]
const choices = [...menu.querySelectorAll('[value]')]
const panels = document.querySelectorAll('.result-panel')

const platforms = document.querySelector('#results .platforms')
const hostButtons = [...platforms.querySelectorAll('button')]
const lastResult = new Map()
function showResult() {
  const current = groups.indexOf(choices[select.selectedIndex].parentNode)
  const host = tabs[current].dataset.platform
  lastResult.set(host, select.value)
  for (const button of hostButtons) button.setAttribute('aria-pressed', button.dataset.platform === host)
  for (const tab of tabs) tab.hidden = tab.dataset.platform !== host
  for (const panel of panels) panel.hidden = panel.id !== select.value
  for (const choice of choices) choice.setAttribute('aria-pressed', choice.value === select.value)
  trigger.querySelector('.selection').textContent = select.selectedOptions[0].textContent
}

function category(index) {
  tabs.forEach((tab, i) => {
    tab.setAttribute('aria-selected', i === index)
    tab.tabIndex = i === index ? 0 : -1
    groups[i].hidden = i !== index
  })
  menu.scrollTop = 0
}

function place() {
  const {left, width, top, bottom} = trigger.getBoundingClientRect()
  const h = document.documentElement.clientHeight
  if ((bottom <= 0 || top >= h) && menu.matches(':popover-open')) {
    menu.hidePopover()
    return
  }
  const above = top > h - bottom && h - bottom < 305
  menu.classList.toggle('above', above)
  menu.style.left = left + 'px'
  menu.style.width = width + 'px'
  menu.style.top = above ? 'auto' : bottom + 7 + 'px'
  menu.style.bottom = above ? h - top + 7 + 'px' : 'auto'
  menu.style.maxHeight = Math.max(0, Math.min(300, (above ? top : h - bottom) - 19)) + 'px'
}

function platform(host) {
  const name = hostButtons.find(b => b.dataset.platform === host).dataset.group
  const index = [...select.children].findIndex(g => g.label === name)
  select.value = lastResult.get(host) ?? groups[index].firstElementChild.value
  showResult()
}
function linkedPlatform() {
  if (location.hash === '#apple-silicon') platform('mac')
}
platforms.hidden = false
for (const button of hostButtons) button.addEventListener('click', () => platform(button.dataset.platform))
window.addEventListener('hashchange', linkedPlatform)
linkedPlatform()
select.addEventListener('change', showResult)
window.addEventListener('pageshow', showResult)
showResult()

if ('showPopover' in menu) {
  select.hidden = true
  trigger.hidden = menu.hidden = false
  let search = '', lastKey = 0
  menu.addEventListener('beforetoggle', event => {
    const opening = event.newState === 'open'
    trigger.setAttribute('aria-expanded', opening)
    if (opening) {
      search = ''
      category(groups.indexOf(choices[select.selectedIndex].parentNode))
      place()
      window.addEventListener('resize', place)
      document.addEventListener('scroll', place, {passive:true})
    } else {
      window.removeEventListener('resize', place)
      document.removeEventListener('scroll', place)
    }
  })
  menu.addEventListener('toggle', () => {
    if (menu.matches(':popover-open') && trigger.matches(':focus-visible'))
      choices[select.selectedIndex].focus()
  })
  tabs.forEach((tab, i) => tab.addEventListener('click', () => category(i)))
  for (const choice of choices) {
    choice.addEventListener('click', () => {
      select.value = choice.value
      showResult()
      menu.hidePopover()
      trigger.focus({preventScroll:true})
    })
  }
  trigger.addEventListener('keydown', event => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      menu.showPopover()
      choices[select.selectedIndex].focus()
    }
  })
  trigger.parentElement.addEventListener('focusout', event => {
    if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) menu.hidePopover()
  })
  menu.addEventListener('keydown', event => {
    if (event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return
    const {key, target} = event
    const i = tabs.findIndex(tab => tab.tabIndex === 0)
    const available = tabs.filter(tab => !tab.hidden)
    const row = [...groups[i].children]
    if (key === 'ArrowRight' || key === 'ArrowLeft') {
      const at = available.indexOf(tabs[i])
      const next = available[(at + (key === 'ArrowRight' ? 1 : -1) + available.length) % available.length]
      category(tabs.indexOf(next))
      next.focus()
    } else if (key === 'ArrowDown' || key === 'ArrowUp') {
      const next = row.indexOf(target) + (key === 'ArrowDown' ? 1 : -1)
      if (next < 0) tabs[i].focus()
      else row[next % row.length].focus()
    } else if (key === 'Home' || key === 'End') {
      const list = tabs.includes(target) ? available : row
      const last = key === 'Home' ? 0 : list.length - 1
      if (list === available) category(tabs.indexOf(list[last]))
      list[last].focus()
    } else if (key.length === 1 && key !== ' ') {
      const char = key.toLowerCase()
      search = event.timeStamp - lastKey > 600 || search === char ? char : search + char
      lastKey = event.timeStamp
      const start = choices.indexOf(target) + (search.length === 1 ? 1 : 0)
      for (let n = 0; n < choices.length; n++) {
        const item = choices.at((start + n) % choices.length)
        const group = groups.indexOf(item.parentNode)
        if (!tabs[group].hidden && item.textContent.toLowerCase().startsWith(search)) {
          category(group)
          item.focus()
          break
        }
      }
    } else return
    event.preventDefault()
  })
}
