# Scint motion

## Timeline

The opening follows the video clock. Both rabbits start together. When Scint finishes, the position of the Cargo rabbit shows how much of the same task Cargo has completed at a constant rate.

| Element | Role | Starts | Duration | Motion | Relationship |
| --- | --- | --- | --- | --- | --- |
| Camera and painted hare, [film.js](launch/film.js#L48) | Lead | 0 | 0.42 | A glint crosses the nose. The hare resolves into paint. | The mark stays attached to the fairing. |
| Skip indicator, [flight.html](src/flight.html#L62) | Support | 0 | 2.32 | The arc follows playback. | Skip is available until the navigation appears. |
| Camera tracking, [film.js](launch/film.js#L49) | Lead | 0.54 | 0.42 | Track down the hull, slow at the engine bells. | The light reaches the bells before ignition. |
| Engine light, [film.js](launch/film.js#L52) | Support | 0.96 | 0.58 | The spill blooms, then dies back into the plume. | The camera holds for the first pulse. |
| Ascent and framing, [launch.js](src/launch.js#L55) | Lead | 1.17 | 1.15 | Pull out of the exhaust to the wordmark. | The crop opens with the lens. |
| Wordmark, [film.js](launch/film.js#L105) | Support | 1.54 | 0.78 | Letters settle on either side of the rocket. | The rocket becomes the i. |
| Live scene, [launch.js](src/launch.js#L80) | Lead | 2.32 | 0.46 | Dissolve from the locked camera into the moving plume. | The rocket and letters stay registered. |
| Headline and benchmark, [style.css](src/style.css#L97) | Support | 2.32 | 0.40 | Rise 8 px together. | The shot reveals both lines. |
| Header, [style.css](src/style.css#L96) | Support | 2.32 | 0.46 | Appear with the sky. | Links work as soon as they appear. |
| Planet, [style.css](src/style.css#L98) | Decoration | 2.40 | 0.34 | Fade above the stationary nose. | Completes the i. |
| [Rabbits](benchmarks/hares.js) | Lead | On entry or task change | 1.65 | Each bound follows distance along the track. | Cargo travels the fraction given by the Scint median divided by the Cargo median. |
| Trails | Support | Together with rabbits | 1.65 | The streaks follow the tail as the rabbit leans into the curve. | Their length follows distance travelled. |
| Touchdown | Support | 1.65 | 0.34 | A few sparks fade over the endpoint. | Both rabbits freeze as Scint arrives. |
| Fabric, [cloth.js](src/cloth.js#L60) | Lead | In view | Continuous | Folds and their shadows travel from pole to hem. | The printed mark follows the same surface. |

## What stays still

The skip label stays under the pointer until the navigation appears. The cold build result travels with its headline. The planet stays at its final size. The benchmark labels, winning ratio and tabs remain readable throughout the race. The terrain and pole hold the flag in place.

## Feel check

Compare [the end of the camera move](qa/output/cut/opening/390-2.32.jpg), [mid-dissolve](qa/output/cut/opening/390-2.55.jpg) and [the live page](qa/output/cut/opening/390-2.79.jpg) on a tall phone. Watch the nose and the top edge of the lettering for any second outline during the dissolve. Escape, scrolling, changing tabs and reduced motion end the opening immediately.

Switch from a cold build to a repeat check. Cargo should be much closer to the finish when Scint arrives. Change tasks mid-stride. Each runner should start again immediately. With reduced motion, show the finish without the run or flash. Both setup panels open below the heading without moving it.

## Scrolling to the moon

The star field trails the rocket as the launch scrolls out. Terrain rises under the race. Each chart row fades in at its measured width. A point of light crosses the last orbit while the letters rise from behind the ridge. These effects follow the viewport in either direction. Browsers without view timelines show the finished composition.

Select Get started, interrupt the glide with a wheel or touch, then try again. The address and focus should change only on arrival. Back should return to the previous section. Keyboard navigation uses native anchors. Reduced motion skips the glide and shows the final scene.
