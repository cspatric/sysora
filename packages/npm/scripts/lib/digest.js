'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');

function sha256(bytes) {
  return crypto.createHash('sha256').update(bytes).digest('hex');
}

function sha256Of(file) {
  return sha256(fs.readFileSync(file));
}

module.exports = { sha256, sha256Of };
