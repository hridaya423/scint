if (location.protocol === 'https:' || location.protocol === 'http:') {
  fetch('https://api.github.com/repos/hridaya423/scint', {referrerPolicy:'no-referrer', credentials:'omit'})
    .then(response => response.ok ? response.json() : null)
    .then(repo => {
      const stars = repo?.stargazers_count
      if (!Number.isSafeInteger(stars) || stars < 0) return
      const count = stars.toLocaleString('en-US', {notation:'compact', maximumSignificantDigits:3})
      for (const link of document.querySelectorAll('nav .star')) {
        link.querySelector('.star-count').textContent = count
        link.title = `Star Scint on GitHub, ${stars.toLocaleString('en-US')} ${stars === 1 ? 'star' : 'stars'}`
        link.setAttribute('aria-label', link.title)
      }
    })
    .catch(() => {})
}
