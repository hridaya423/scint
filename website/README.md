# The Scint website

[tryscint.dev](https://tryscint.dev/) runs from this directory. The race and Linux tables use the [Linux and WSL 2 measurements](../benchmarks/2026-12-31). The [Apple Silicon tables](benchmarks/mac.mjs) read the [Mac measurements](../benchmarks/apple-silicon). Link directly to them with `#apple-silicon`. The Pages checks compare each installer’s archive digest and compiler ID with the corresponding measurements.

## Update the Mac numbers

Start with the [Mac benchmark instructions](../benchmarks/apple-silicon#reproduce-it). Run `python3 ../benchmarks/apple-silicon/verify.py` from this directory before building. The charts read six rounds in `mac.jsonl` and the 432 timed launches in `programs.jsonl`. The method notes on clean builds and checks also show a separate two-round measurement from `m4.jsonl`. Keep those sets separate. The site uses `build.json` for the source link, compiler ID and date.

Build the local preview before running the browser tests. They open `qa/output/liftoff.html`. Running only the Pages build leaves that file untouched. The Pages checks also verify the Mac installer itself against the published installer digest.

## Build and check it

From this directory, use Node.js 24 and npm. The tests launch an installed copy of Chrome with WebGPU. They also exercise reduced motion and the fallback for machines without GPU access.

```sh
npm ci
npm run build
npm test
npm run build:pages
node qa/analytics.mjs
```

Open `qa/output/liftoff.html` for a self-contained local preview. The checks save screenshots in `qa/output`. The Pages build puts the public site in `dist`, with a separate 3D bundle and video.

The hosted site fetches the star count from GitHub. To include a count in an offline preview, set `SCINT_STAR_COUNT` to the repository’s current star count before building.

## Website analytics

The production homepage and four guides send cookieless events to PostHog. The [tracker](src/analytics.js) skips previews, automated browsers, Global Privacy Control and Do Not Track. It sends canonical paths and groups referring domains into known sources, Other or Direct. It never sends query strings, fragments, command text or clipboard contents. It writes no cookies or browser storage.

PostHog uses the request IP, browser user agent and hostname to estimate visitors with a daily hash. It strips the IP and raw user agent before storing the event. Leave **Enable cookieless tracking** on in the project's Web analytics settings. The dashboard counts clicks on the install command. It cannot tell whether someone installed or ran Scint. The installer and compiler contain no website tracking.

The [browser test](qa/analytics.mjs) intercepts all requests and checks the event payloads and storage without sending test traffic.

## Work on the site

- [Homepage](src/flight.html), [styles](src/style.css) and [flight controls](src/launch.js)
- [Race](benchmarks/benchmarks.html), [rabbits](benchmarks/hares.js), [race clock](benchmarks/orbit.js), [benchmark tables](benchmarks/results.mjs), [chart styles](benchmarks/results.css) and [metric picker](benchmarks/picker.js)
- [How Scint works](src/article.html)
- [Design](DESIGN.md) and [motion](choreography.md)

The build includes the licenses for [Geist](type/Geist-OFL.txt), [Departure Mono](type/DepartureMono-OFL.txt) and Three.js. The rocket, film and terrain assets are checked in. You can edit the page and run its tests without rendering the film again.
