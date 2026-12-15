// One third of pf-host.test.js, so npm test runs the three beside each other (its comment says why).
process.env.PF_PART = 'aux';
require('./pf-host.test.js');
