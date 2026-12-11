// The version being built can be ahead of the public stable channel.
const repo = 'caamer20/Telegram-Drive';
const api = 'https://api.github.com/repos/' + repo + '/releases/';
const releases = 'https://github.com/' + repo + '/releases';
const stable = /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;

function checkReadme(readme) {
  const download = readme.split('## Download and install\n')[1]?.split('\n## ')[0];
  if (!download?.includes('[Latest stable desktop release](' + releases + '/latest)') ||
      /\/releases\/download\/v/i.test(readme)) {
    throw new Error('README must link to the latest stable desktop release, not unpublished installer URLs');
  }
  const version = download.match(/Android \/ Google TV \*\*(\d+\.\d+\.\d+)\*\*/)?.[1];
  const tag = 'Androidv' + version;
  const name = 'Telegram-Drive-v' + version + '-android-universal.apk';
  if (!version || !readme.includes('[Download Android ' + version + '](' + releases + '/tag/' + tag + ')') ||
      ['Android phones and tablets', 'Android TV / Google TV'].some(platform =>
        !download.split('\n').find(line => line.startsWith('| **' + platform + '** |'))?.includes('(' + releases + '/download/' + tag + '/' + name + ')'))) {
    throw new Error('README Android and TV downloads must use the independent signed universal APK');
  }
  return { tag, name };
}

async function published(channel) {
  const response = await fetch(api + channel, { redirect: 'error', signal: AbortSignal.timeout(15_000) });
  if (!response.ok) throw new Error('GitHub release ' + channel + ' HTTP ' + response.status);
  const data = await response.json();
  if (data?.draft !== false || data.prerelease !== false || !Array.isArray(data.assets) ||
      (channel === 'latest' ? !stable.test(data.tag_name) : channel !== 'tags/' + data.tag_name)) {
    throw new Error('Expected a published stable release for ' + channel);
  }
  return data;
}

function asset(release, name) {
  const matches = release.assets.filter(item => item?.name === name);
  const item = matches[0];
  if (matches.length !== 1 || item.state !== 'uploaded' || !Number.isSafeInteger(item.size) || item.size <= 0 ||
      item.browser_download_url !== releases + '/download/' + release.tag_name + '/' + name) {
    throw new Error('Missing or invalid asset ' + name + ' on ' + release.tag_name);
  }
  return item;
}

async function desktopRelease() {
  const release = await published('latest');
  const v = release.tag_name.slice(1);
  const files = {
    windows: 'Telegram.Drive_' + v + '_x64-setup.exe',
    apple: 'Telegram.Drive_' + v + '_aarch64.dmg',
    intel: 'Telegram.Drive_' + v + '_x64.dmg',
    appImage: 'Telegram.Drive_' + v + '_amd64.AppImage',
    deb: 'Telegram.Drive_' + v + '_amd64.deb',
    rpm: 'Telegram.Drive-' + v + '-1.x86_64.rpm',
    arch: 'telegram-drive-bin-' + v + '-1-x86_64.pkg.tar.zst',
  };
  for (const name of Object.values(files)) asset(release, name);
  return { release, files };
}

async function checkPublishedDownloads(android) {
  const { release, files } = await desktopRelease();
  const apk = await published('tags/' + android.tag);
  asset(apk, android.name);
  console.log('[preflight] Verified ' + Object.keys(files).length + ' desktop downloads on ' + release.tag_name + ' and the independent APK on ' + apk.tag_name + '.');
}

module.exports = { checkReadme, checkPublishedDownloads, desktopRelease, asset };
