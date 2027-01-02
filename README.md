<p align="center">
  <img src="data/logo/halfling-horizontal-on-light.svg#gh-light-mode-only" width="360" alt="halfling">
  <img src="data/logo/halfling-horizontal-on-dark.svg#gh-dark-mode-only" width="360" alt="halfling">
  <br>A desktop shell for niri, in Rust and GTK.
</p>

# What is this?
Halfling is a GTK4-based desktop environment built on top of a (lightly customized) Niri window manager focused on horizontal tiling that I've built for my own personal use case. The bulk of my usage of computers is on a laptop, so I've built a desktop that allows me to use the trackpad and keyboard as the primary input devices.

Building on top of Niri allows Halfling to maximize work space for small screens - horizontally tiled applications can easily replace the workflow of multiple monitors and vertically-stacked workspaces make it easy to separate projects while maintaining an orderly work flow. 

Using the GNOME software ecosystem, there are plenty of GTK4 apps that will immediately feel at home in Halfling without the forced simplicity that is inherent to that ecosystem. This is not to say that Halfling is an ultra-customizable desktop environment - it is just *my* opinionated environment, away from the overhead of someone else's opinionated environment.

## What this is not
**This is not a GNOME fork, extension, or add-on.** I'm building Halfling on GTK4 and Adwaita. I like the ethos of GNOME but their idea of simplicity differs from mine and building extensions to make a desktop work the way I wanted, and then having those extensions break on every update, led to this project.

**This is not a community project.** This is a boy and his robot building a desktop environment that is built in a very opinionated way. I'm happy if you like to use your computer the same way that I do and want to try this out, but I am not actively seeking contributions. 

**This is not an AI-free project.** This project was created with heavy LLM assistance. A human being is thoroughly bug testing and orchestrating all work, but if you don't like "slop", this project is not for you. 

# Anything else?
I'm currently targeting NixOS. This is subject to change. I'm concurrently creating Arch Linux builds as well. There will be Debian builds in the future when this is stable enough to run on my servers, as well. For now, this is laptop-forward, but I have trackpads on everything so most of it should map pretty well. 

## Bugs
This is extremely new software; despite this, we are building on very solid ground and the desktop environment is already pretty usable. If you do use this and find bugs, please submit them. Just because I'm not asking for pull requests doesn't mean I don't appreciate the input. 