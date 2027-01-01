// A read-only git:// origin for LiveProjectTests. The live host owns the
// loopback listener so the shell's existing cleanup closes it too.
const { spawn } = require('node:child_process');
const { once } = require('node:events');
const { createServer } = require('node:net');

module.exports = async function serveOrigin(projects) {
  const server = createServer({ pauseOnConnect: true }, (socket) => {
    // Let Git handle each connection, allowing only the synthetic bare repo.
    const daemon = spawn('git', [
      'daemon', '--inetd', '--init-timeout=5', '--timeout=15',
      '--disable=receive-pack', '--forbid-override=receive-pack',
      '--disable=upload-archive', '--forbid-override=upload-archive',
      '--strict-paths', '--export-all', `--base-path=${projects}`, `${projects}/origin.git`,
    ], { stdio: [socket, socket, 'inherit'] });
    daemon.on('error', (err) => console.error(`FAIL ${err.message}`));
    socket.destroy();
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return server;
};
