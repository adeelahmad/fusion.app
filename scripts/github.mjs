#!/usr/bin/env node
// The two GitHub calls the release workflow makes (Node's own fetch, no packages). The body is read from stdin.
//   node scripts/github.mjs pr HEAD BASE TITLE      open the pull request HEAD -> BASE, or update the open one
//   node scripts/github.mjs release TAG NAME        make the GitHub release for TAG, or update it
// Needs GITHUB_TOKEN and GITHUB_REPOSITORY (owner/name), as GitHub Actions sets them.
import { readFileSync } from "node:fs";

const [cmd, a, b, c] = process.argv.slice(2);
const token = process.env.GITHUB_TOKEN;
const repo = process.env.GITHUB_REPOSITORY;
const api = process.env.GITHUB_API_URL || "https://api.github.com";
if (!token || !repo) fail("GITHUB_TOKEN and GITHUB_REPOSITORY are needed (the release workflow sets both).");
const body = readFileSync(0, "utf8");

function fail(msg) {
  console.error(msg);
  process.exit(1);
}

async function gh(method, path, data) {
  let res;
  try {
    res = await fetch(`${api}/repos/${repo}${path}`, {
      method,
      headers: {
        authorization: `Bearer ${token}`,
        accept: "application/vnd.github+json",
        "x-github-api-version": "2022-11-28",
        "content-type": "application/json",
      },
      body: data ? JSON.stringify(data) : undefined,
    });
  } catch (e) {
    fail(`Couldn't reach GitHub (${api}): ${e.cause?.message ?? e.message}`);
  }
  const text = await res.text();
  const json = text ? JSON.parse(text) : null;
  if (!res.ok && res.status !== 404) {
    let hint = "";
    if (res.status === 403 && /create.*pull request/i.test(text))
      hint =
        "\nGitHub Actions may not open pull requests in this repository. Turn on Settings › Actions › General › " +
        '"Allow GitHub Actions to create and approve pull requests", or run `make release` on your computer instead.';
    fail(`GitHub said ${res.status} to ${method} ${path}: ${json?.message ?? text}${hint}`);
  }
  return res.ok ? json : null;
}

if (cmd === "pr") {
  const [head, base, title] = [a, b, c];
  const owner = repo.split("/")[0];
  const open = await gh("GET", `/pulls?state=open&head=${owner}:${encodeURIComponent(head)}&base=${base}`);
  if (open && open.length) {
    const pr = await gh("PATCH", `/pulls/${open[0].number}`, { title, body });
    console.log(`Updated the release pull request: ${pr.html_url}`);
  } else {
    const pr = await gh("POST", "/pulls", { head, base, title, body });
    console.log(`Opened the release pull request: ${pr.html_url}`);
  }
} else if (cmd === "release") {
  const [tag, name] = [a, b];
  const found = await gh("GET", `/releases/tags/${encodeURIComponent(tag)}`);
  if (found) {
    await gh("PATCH", `/releases/${found.id}`, { name, body });
    console.log(`Updated the GitHub release ${tag}: ${found.html_url}`);
  } else {
    const r = await gh("POST", "/releases", { tag_name: tag, name, body });
    console.log(`Made the GitHub release ${tag}: ${r.html_url}`);
  }
} else {
  fail("usage: github.mjs pr HEAD BASE TITLE | release TAG NAME   (body on stdin)");
}
