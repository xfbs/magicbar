# magicbar.org

The magicbar website, built with [Zola](https://www.getzola.org/) 0.23. It's design direction C, "Instrument manual". The web app (`../web/`) is built into it at `/app/`.

## Run it

```sh
just site          # from the repository root: builds the web app in, serves at http://127.0.0.1:1111
zola serve         # just the site (no /app/), reloads as you edit
just site-build    # the finished site in public/, as CI builds it
```

CI publishes it to GitHub Pages (magicbar.org) on every push to `main`: `.github/workflows/site.yml`.

## Where things live

| What | File |
| --- | --- |
| Homepage copy (headline, functions, signals, install methods) | `content/_index.md`, in the `[extra]` block |
| Site-wide settings (nav, GitHub link, flasher URL, license) | `config.toml` |
| Homepage layout | `templates/index.html` |
| Header and footer | `templates/base.html` |
| Manual pages | `content/docs/*.md`, ordered by `weight` |
| Manual layout (contents rail, § numbering) | `templates/section.html`, `templates/page.html` |
| All styling and colours | `static/css/site.css` (variables at the top) |
| The LED panel | `static/js/led-panel.js` (a `<led-panel>` web component) |
| Components for Markdown (the panel) | `templates/components.html` |

## The LED panel

In templates:

```html
<led-panel mode="cycle" text="LUNCH WITH JO 12:30"></led-panel>
```

In Markdown, use the component (Zola 0.23 has components, not shortcodes):

```
{{ <panel text="HELLO" /> }}
{{ <panel mode="clock" /> }}
```

The modes are `clock`, `text` and `cycle`, which alternates between the two every 7 seconds. Text that doesn't fit scrolls. If a visitor has reduced motion turned on, it stays still. The afterglow is a CSS transition: dots turn on in 0.06s and fade out over 1.9s.

## Manual pages

Add a Markdown file to `content/docs/`:

```
+++
title = "Writing apps"
weight = 3
+++

## First section
```

Every `##` heading is numbered automatically (§ 01, § 02…), and the page shows up in the contents rail.

## Fonts

The site loads Archivo and IBM Plex Mono from Google Fonts. To self-host them, download the files into `static/fonts/`, add `@font-face` rules to `site.css`, and remove the two Google `<link>`s from `templates/base.html`. Archivo is a variable font with a width axis, which the condensed labels and wide headlines rely on. Keep the variable version.

## Still to fill in

The fonts come from Google Fonts; self-host them (see *Fonts*) to keep visitors'
addresses away from Google.
