# PaneSkin showcase

Use Node.js 24 and npm. From the repository root:

```sh
npm --prefix site ci
npm --prefix site run dev
```

Open the local URL printed by Astro, under `/paneskin/`. To check the production
build, run `npm --prefix site run build` and `npm --prefix site run preview`.
The GitHub Pages workflow publishes the static output in `site/dist`.

Update the installation guide in `docs/install.md`. Astro renders the same
Markdown on the website. Theme notices come from the prebuild packages.

The preview media in `site/public/media` is an offline composition of the
shipped theme frames in an illustrative terminal layout. The Huawei preview
shortens some idle holds. Posters and MP4 files share the same framing.
The repository README also uses these posters.
