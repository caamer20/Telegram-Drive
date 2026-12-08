// Configure release signing on the current GitHub-hosted runner.
const fs = require('node:fs');
const path = require('node:path');

const value = name => (process.env[name] || '').trim();

function exportEnv(name, input) {
  if (/[\r\n]/.test(input)) throw new Error(`${name} must be a single line.`);
  fs.appendFileSync(process.env.GITHUB_ENV, `${name}=${input}\n`);
}

function requireAll(provider, names) {
  const missing = names.filter(name => !value(name));
  if (missing.length) throw new Error(`${provider} signing is partly configured. Missing: ${missing.join(', ')}`);
}

function unsigned(platform) {
  console.log(`::warning::${platform} signing credentials are not configured; this build is not platform-signed.`);
}

function configureWindows() {
  const azure = ['AZURE_CLIENT_ID', 'AZURE_CLIENT_SECRET', 'AZURE_TENANT_ID',
    'AZURE_TRUSTED_SIGNING_ENDPOINT', 'AZURE_TRUSTED_SIGNING_ACCOUNT', 'AZURE_TRUSTED_SIGNING_PROFILE'];
  const signpath = ['SIGNPATH_API_TOKEN', 'SIGNPATH_ORG_ID', 'SIGNPATH_PROJECT_SLUG', 'SIGNPATH_POLICY_SLUG'];
  const appConfig = 'SIGNPATH_APP_ARTIFACT_CONFIG';
  const installerConfig = 'SIGNPATH_INSTALLER_ARTIFACT_CONFIG';
  const hasAzure = azure.some(value);
  const hasSignPath = [...signpath, appConfig, installerConfig].some(value);
  if (hasAzure && hasSignPath) throw new Error('Both Azure and SignPath are configured. Select one Windows signing provider.');
  if (!hasAzure && !hasSignPath) return unsigned('Windows');

  if (hasSignPath) {
    requireAll('SignPath', signpath);
    exportEnv(appConfig, value(appConfig) || 'windows-app-exe');
    exportEnv(installerConfig, value(installerConfig) || 'windows-nsis-installer');
    exportEnv('WINDOWS_SIGNING_PROVIDER', 'signpath');
  } else {
    requireAll('Azure', azure);
    const fields = azure.slice(3).map(name => {
      if (!/^[A-Za-z0-9:/._-]+$/.test(value(name))) throw new Error(`${name} contains unexpected characters.`);
      return value(name);
    });
    const [endpoint, account, profile] = fields;
    const signCommand = `artifact-signing-cli -e ${endpoint} -a ${account} -c ${profile} -d "Telegram Drive" %1`;
    fs.writeFileSync('app/src-tauri/tauri.signing.conf.json', JSON.stringify({ bundle: { windows: { signCommand } } }));
    exportEnv('SIGNING_ARGS', '--config src-tauri/tauri.signing.conf.json');
    exportEnv('WINDOWS_SIGNING_PROVIDER', 'azure');
  }
  exportEnv('PLATFORM_SIGNING', 'windows');
}

function configureMac() {
  const names = ['MAC_CERTIFICATE', 'MAC_CERTIFICATE_PASSWORD', 'MAC_SIGNING_IDENTITY',
    'MAC_API_ISSUER', 'MAC_API_KEY_ID', 'MAC_API_KEY_P8'];
  if (!names.some(value)) return unsigned('macOS');
  requireAll('macOS', names);
  const keyPath = path.join(process.env.RUNNER_TEMP, `AuthKey_${value('MAC_API_KEY_ID')}.p8`);
  fs.writeFileSync(keyPath, value('MAC_API_KEY_P8') + '\n', { mode: 0o600 });
  exportEnv('APPLE_CERTIFICATE', value('MAC_CERTIFICATE').replace(/\s+/g, ''));
  exportEnv('APPLE_CERTIFICATE_PASSWORD', value('MAC_CERTIFICATE_PASSWORD'));
  exportEnv('APPLE_SIGNING_IDENTITY', value('MAC_SIGNING_IDENTITY'));
  exportEnv('APPLE_API_ISSUER', value('MAC_API_ISSUER'));
  exportEnv('APPLE_API_KEY', value('MAC_API_KEY_ID'));
  exportEnv('APPLE_API_KEY_PATH', keyPath);
  exportEnv('PLATFORM_SIGNING', 'macos');
}

if (process.env.RUNNER_OS === 'Windows') configureWindows();
if (process.env.RUNNER_OS === 'macOS') configureMac();
