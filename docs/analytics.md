# Website analytics

The project website, fusion.app.adeelahmad.net, counts visits and clicks through Google Tag Manager (container
`GTM-5RQ37FL8`), which forwards them to Google Analytics. This is the website. The Fusion app sends nothing unless its user opts in to
anonymous usage statistics; those go to Google Analytics through the Measurement Protocol and are listed in
[usage-stats.md](usage-stats.md) ([privacy](../PRIVACY.md)).

The events come from `site/track.js`, which `rust/tools/site_build.py` puts in every page. Each one is a `dataLayer`
push with an `event` name and the parameters below; every event also carries `page_path`. Nothing personal is sent:
no names, no email addresses, nothing typed except feature-list searches.

## Events

| Event | When | Parameters |
|---|---|---|
| `file_download` | A link to a release or a release file is clicked (the Download buttons) | `link_url`, `link_text`, `file_name` (the asset, when the link is to one file), `release` (tag, or `latest`), `visitor_os` (`macos`, `linux`, `windows`, `ios`, `android`, `other`), `section` |
| `github_click` | Any other link to the GitHub repository | `link_url`, `link_text`, `github_target` (`repo`, `file`, `issues`, `discussions`, `pulls`, `star`), `section` |
| `outbound_click` | A link to any other website | `link_url`, `link_domain`, `link_text`, `section` |
| `cta_click` | A button or top-menu link (Download, Docs, Install, Catalogue, Privacy, the tour's buttons) | `link_url`, `link_text`, `section` |
| `search` | Someone searches the feature list (home page or catalogue), sent once they stop typing | `search_term`, `search_where` (`home` or `catalogue`) |
| `copy_command` | A command is copied (install, clone, MCP set-up) | `command` (first line, at most 100 characters), `section` |
| `scroll_depth` | The page is scrolled to 25, 50, 75 and 100% | `percent_scrolled`, `page_type` (`home`, `catalogue`, `mcp`, `doc`) |
| `tour_chapter` | A chapter of the scroll tour comes on screen, once per chapter | `chapter` (such as `capture` or `learn`), `chapter_label`, `chapters_seen`, `chapters_total` |
| `doc_view` | A documentation page is opened | `doc_title`, `doc_path` |

`section` is the part of the page the link is in (its `id` or label, such as `tour-learn`, `Site` or `footer`).

## Set up Google Analytics (once, in Tag Manager)

1. In [Tag Manager](https://tagmanager.google.com), open the container `GTM-5RQ37FL8`.
2. **Variables › User-Defined › New › Data Layer Variable** for each parameter you want in reports: `link_url`,
   `link_text`, `file_name`, `release`, `visitor_os`, `github_target`, `link_domain`, `search_term`, `search_where`,
   `command`, `percent_scrolled`, `page_type`, `chapter`, `chapter_label`, `doc_title`, `section`.
3. **Triggers › New › Custom Event**, event name
   `file_download|github_click|outbound_click|cta_click|search|copy_command|scroll_depth|tour_chapter|doc_view`, tick
   *Use regex matching*.
4. **Tags › New › Google Analytics: GA4 Event**, your Measurement ID, event name `{{Event}}`, and an event parameter
   row per variable from step 2 (name = the parameter, value = its variable). Fire it on the trigger from step 3.
5. If the container has no Google tag yet: **Tags › New › Google tag** with the same Measurement ID, on *All Pages*.
6. **Preview** the site to see the events arrive, then **Submit**.
7. In Google Analytics, **Admin › Custom definitions › Create custom dimension** (scope *Event*) for the parameters
   you want to break reports down by, such as `visitor_os`, `chapter`, `github_target` and `search_term`. Mark
   `file_download` as a key event (**Admin › Events**) to count downloads as conversions.

Useful reports: *Engagement › Events* filtered to `file_download` by `visitor_os`; an *Explore › Funnel* of
`tour_chapter` from `capture` to `reach` to see where visitors stop; `search` by `search_term` to see what people
look for.

## The app's usage statistics (opt-in)

When a user says yes (ADR-107), the app sends `fusion_install`, `fusion_update` (`from_version`), `fusion_active`
and `fusion_feature` (`feature`, `uses`) events, each with `app_version`, `os` and `arch`, and those three as user
properties too. To see them:

1. In Google Analytics, **Admin › Data streams › Add stream › Web** (any URL, such as the website's), or use the
   website's stream. Note its measurement id (`G-…`).
2. In that stream, **Measurement Protocol API secrets › Create**.
3. Add both as Actions secrets on the repository that builds releases: `FUSION_GA_MEASUREMENT_ID` and
   `FUSION_GA_API_SECRET`. The Desktop workflow builds them in; builds without them never ask.
4. **Admin › Custom definitions**: event-scoped dimensions `feature`, `from_version`, `app_version`, `os`, `arch`,
   and a custom metric `uses` (unit: standard), so reports can break counts down by them.

Useful reports: *Engagement › Events* for `fusion_install` by `os` (installs), `fusion_active` users by
`app_version` (versions in use), and `fusion_feature` summed `uses` by `feature`.

## Download counts from GitHub

GitHub counts each release file's downloads itself, including people who skip the website. To see them:

```sh
python3 -I rust/tools/release_downloads.py                       # every release and file, with totals
python3 -I rust/tools/release_downloads.py --json > downloads.json  # the same, for a spreadsheet
```

It reads the public releases API (no token needed; set `GITHUB_TOKEN` to avoid the hourly limit of 60 requests).
`--repo owner/name` picks another repository; the default is `adeelahmad/fusion.app`. GitHub also shows stars, forks,
clones and visitors under the repository's **Insights › Traffic** (the last 14 days only).
