#!/usr/bin/env node
'use strict';

const { exitCodeForSignal, main, shouldReraise } = require('../lib/launch');

main(process.argv.slice(2)).then(
  ({ code, signal }) => {
    if (signal) {
      process.exitCode = exitCodeForSignal(signal);
      if (shouldReraise(signal)) {
        process.kill(process.pid, signal);
      }
      return;
    }
    process.exitCode = code ?? 1;
  },
  (error) => {
    process.stderr.write(`sysora: ${error.stack ?? error}\n`);
    process.exitCode = 1;
  },
);
