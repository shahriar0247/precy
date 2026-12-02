async page => {
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.addInitScript(() => {
    const state = {
      version: 'test', running: false, role: 'host', platform: 'linux', wayland: true,
      permissions: 'Generated test environment', local_display: { w: 1920, h: 1080 },
      screens: [], discovered: [], connections: [], shortcuts: 'automatic', shortcut_rules: [],
      mouse_hz: 1000, clipboard: { enabled: false, peer: '', files: false },
      clipboard_status: null, video: {}, virtual_display: {},
    };
    window.__clipboardCalls = [];
    window.__TAURI_INTERNALS__ = {
      metadata: { currentWebview: { label: 'main' }, currentWindow: { label: 'main' } },
      transformCallback: () => 1,
      unregisterCallback: () => {},
      invoke: async (command, args) => {
        if (command !== 'control') return command === 'viewer_detached' ? false : 1;
        if (args.command === 'status') return structuredClone(state);
        if (args.command === 'clipboard_send') { window.__clipboardSendCount = (window.__clipboardSendCount || 0) + 1; return { queued:true }; }
        if (args.command === 'files') return { transfers: [], received: [] };
        if (args.command === 'clipboard_settings') {
          window.__clipboardCalls.push(structuredClone(args.arguments));
          state.clipboard = args.arguments;
          state.clipboard_status = args.arguments.enabled
            ? { state: 'Remote clipboard ready to paste', error: null, sent: 3, received: 4 } : null;
          return { saved: true };
        }
        return {};
      },
    };
  });
  await page.reload();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const enable = page.getByRole('button', { name: 'Enable clipboard sharing', exact: true });
  if (!(await enable.isDisabled())) throw Error('Enable must require a peer');
  await page.getByRole('textbox', { name: 'Clipboard peer address' }).fill('192.0.2.2');
  await page.getByRole('checkbox', { name: /Also share copied files/ }).check();
  await enable.click();
  await page.getByRole('button', { name: 'Disable clipboard sharing', exact: true }).waitFor();
  if (!(await page.getByRole('textbox', { name: 'Clipboard peer address' }).isDisabled())) throw Error('Active peer edit must be disabled');
  const calls = await page.evaluate(() => window.__clipboardCalls);
  if (JSON.stringify(calls) !== JSON.stringify([{enabled:true, peer:'192.0.2.2', files:true}])) throw Error('Incorrect enable payload');
  if (!(await page.getByRole('status').textContent()).includes('3 sent · 4 received')) throw Error('Missing transfer status');
  await page.getByRole('button', { name: 'Share clipboard now', exact: true }).click();
  if (await page.evaluate(() => window.__clipboardSendCount) !== 1) throw Error('Manual clipboard send did not reach IPC');
  await page.getByRole('button', { name: 'Disable clipboard sharing', exact: true }).click();
  await enable.waitFor();
  if (!(await page.getByRole('status').textContent()).includes('off')) throw Error('Missing disabled state');
  if (errors.length) throw Error(errors.join('; '));
  console.log('Clipboard settings: required peer, files opt-in, enable payload, active edit lock, status, and disable passed. Mock IPC only.');
  return {passed: true, scope: 'Clipboard settings with mock IPC'};
}
