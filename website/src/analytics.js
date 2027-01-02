(() => {
  if (location.origin !== 'https://tryscint.dev' || navigator.globalPrivacyControl ||
      navigator.doNotTrack === '1' || navigator.webdriver) return

  // Use the build's canonical URL, never the visitor's query string or fragment.
  const page = new URL(document.querySelector('link[rel="canonical"]').href)
  if (page.origin !== location.origin || page.pathname !== location.pathname) return

  // Only send known source groups. Private hostnames and referrer paths stay local.
  const host = document.referrer ? new URL(document.referrer).hostname : ''
  const sources = ['github.com', 'news.ycombinator.com', 'reddit.com', 'x.com', 't.co',
    'lobste.rs', 'bsky.app', 'linkedin.com', 'duckduckgo.com', 'bing.com',
    'google.com', 'google.co.uk', 'chatgpt.com', 'rust-lang.org', 'docs.rs', 'crates.io']
  const domain = sources.find(name => host === name || host.endsWith('.' + name))
  const source = !host ? 'Direct' : host === page.hostname ? 'Internal' : domain || 'Other'
  const device = /iPad|Tablet/i.test(navigator.userAgent) ? 'Tablet'
    : /Mobile|Android/i.test(navigator.userAgent) ? 'Mobile' : 'Desktop'

  const token = 'phc_wNUgMhELfX53cF3pg3X3WrqcD678J8dKxh3z9rXhGsWa'
  function capture(event, fields = {}) {
    // PostHog needs the user agent for the daily hash and strips it during ingestion.
    const properties = {
      token, $lib: 'web', $raw_user_agent: navigator.userAgent,
      distinct_id: '$posthog_cookieless', $cookieless_mode: true, $process_person_profile: false,
      $host: page.host, $pathname: page.pathname, $current_url: page.href, $device_type: device,
      $referring_domain: domain || (host ? source : '$direct'), source, ...fields
    }
    fetch('https://us.i.posthog.com/e/', {
      method: 'POST', credentials: 'omit', referrerPolicy: 'no-referrer',
      keepalive: true, redirect: 'error',
      body: JSON.stringify({
        api_key: token,
        batch: [{uuid: crypto.randomUUID(), timestamp: new Date().toISOString(), event, properties}]
      })
    }).catch(() => {})
  }

  function start() {
    capture('$pageview')
    document.addEventListener('click', e => {
      const el = e.target.closest('a, button')
      if (!el) return
      if (el.matches('a[href="#get-started"], a[href="/#get-started"]')) capture('Get started clicked')
      if (el.hostname === 'github.com') {
        const target = el.matches('.sponsor') ? 'Sponsor' : el.matches('.star') ? 'Star'
          : el.pathname.includes('/releases/') ? 'Release files' : 'Repository'
        capture('GitHub clicked', {target})
      }
      if (el.matches('.bm-tasks [data-task]')) {
        const task = ['Cold build', 'Rebuild', 'Check after build', 'Repeat check'][el.dataset.task]
        if (task) capture('Benchmark selected', {task})
      }
      if (el.matches('.instructions .copy')) {
        const label = el.closest('.command').querySelector('pre').dataset.label
        if (label === 'Install Scint') capture('Install copy clicked')
      }
    }, true)
    for (const install of document.querySelectorAll('.instructions details:has([data-label="Install Scint"])')) {
      install.addEventListener('toggle', () => {
        if (install.open) capture('Install instructions opened')
      })
    }
    const questions = ['Overview', 'Project changes', 'Build speed', 'Memory', 'Production use', 'Platforms', 'Switching back']
    for (const [i, item] of document.querySelectorAll('#faq details').entries()) {
      const question = questions[i]
      item.addEventListener('toggle', () => {
        if (item.open) capture('FAQ opened', {question})
      })
    }
    if (!('IntersectionObserver' in window)) return
    const observer = new IntersectionObserver(entries => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue
        observer.unobserve(entry.target)
        capture('Section viewed', {section: entry.target.id})
      }
    }, {rootMargin: '0px 0px -20% 0px'})
    document.querySelectorAll('#benchmarks, #faq, #get-started').forEach(el => observer.observe(el))
  }

  if (document.prerendering) document.addEventListener('prerenderingchange', start, {once: true})
  else start()
})()
