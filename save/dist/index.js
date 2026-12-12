// Shim for the save action: the shared entry point lives at the repo
// root in dist/index.js; this file only selects save mode before
// loading it. Keeping the logic in one place avoids the drift that
// duplicated shell blocks caused previously.
'use strict';

process.env.UCACHE_ACTION_MODE = 'save';
require('../../dist/index.js');
