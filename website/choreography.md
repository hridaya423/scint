# Scint motion

## Timeline

The opening follows the video clock. The race follows one shared replay clock. Both use seconds from the start of their own shot.

| Element | Role | Starts | Duration | Motion | Relationship |
| --- | --- | --- | --- | --- | --- |
| Camera and painted hare, [film.js](launch/film.js#L48) | Lead | 0 | 0.42 | A glint crosses the nose. The hare resolves into paint. | The mark stays attached to the fairing. |
| Skip indicator, [flight.html](src/flight.html#L62) | Support | 0 | 2.32 | The arc follows playback. | Skip is available until the navigation appears. |
| Camera tracking, [film.js](launch/film.js#L49) | Lead | 0.54 | 0.42 | Track down the hull, slow at the engine bells. | The light reaches the bells before ignition. |
| Engine light, [film.js](launch/film.js#L52) | Support | 0.96 | 0.58 | The spill blooms, then dies back into the plume. | The camera holds for the first pulse. |
| Ascent and framing, [launch.js](src/launch.js#L55) | Lead | 1.17 | 1.15 | Pull out of the exhaust to the wordmark. | The crop opens with the lens. |
| Wordmark, [film.js](launch/film.js#L105) | Support | 1.54 | 0.78 | Letters settle on either side of the rocket. | The rocket becomes the i. |
| Live scene, [launch.js](src/launch.js#L80) | Lead | 2.32 | 0.46 | Dissolve from the locked camera into the moving plume. | The rocket and letters stay registered. |
| Headline and compatibility, [style.css](src/style.css#L97) | Support | 2.32 | 0.40 | Rise 8 px together. | The shot reveals both lines. |
| Header, [style.css](src/style.css#L96) | Support | 2.32 | 0.46 | Appear with the sky. | Links work as soon as they appear. |
| Planet, [style.css](src/style.css#L98) | Decoration | 2.40 | 0.34 | Fade above the stationary nose. | Completes the i. |
| Pixel runners, [benchmarks.html](benchmarks/benchmarks.html#L291) | Lead | 0 | 1.38 | Push off, accelerate, then stretch the last bound in slow motion. | The same fraction of elapsed time drives both lanes. |
| Clock, [benchmarks.html](benchmarks/benchmarks.html#L342) | Support | 0 | 1.38 | Count up to the first completion. | The displayed time determines each nose position. |
| Tracks and dust, [benchmarks.html](benchmarks/benchmarks.html#L316) | Decoration | First footfall | Through finish | Trail the runners. | Dust lifts at push-off. |
| Finish stripe, [benchmarks.html](benchmarks/benchmarks.html#L328) | Support | 1.38 | 0.24 | A short exposure catches the winner, then fades. | Both hares freeze on contact. |
| Fabric, [cloth.js](src/cloth.js#L60) | Lead | In view | Continuous | Folds and their shadows travel from pole to hem. | The printed mark follows the same surface. |

## What stays still

The skip label stays under the pointer until the navigation appears. The compatibility line travels with its headline. The planet stays at its final size. The benchmark labels, winning ratio and tabs remain readable during the replay. The terrain and pole hold the flag in place.

## Feel check

Compare [the end of the camera move](qa/output/cut/opening/390-2.32.jpg), [mid-dissolve](qa/output/cut/opening/390-2.55.jpg) and [the live page](qa/output/cut/opening/390-2.79.jpg) on a tall phone. Watch the nose and the top edge of the lettering for any second outline during the dissolve. In the [race frames](qa/output/verified/run.png), check the first frame where the nose touches the stripe. The replay clock must stop there, even when stock Rust wins. Escape, scrolling, changing tabs and reduced motion end the opening immediately.
