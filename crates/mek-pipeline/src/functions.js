// mek's functions, as the program gets them. Each call gives a job: what a promise is to `await`, and it tells mek
// when something waits for it. So a forgotten `await` is found also if the job has ended by then.
const job = (id, answer) => {
  const wait = () => (__waits(id), answer);
  return {
    then: (done, failed) => wait().then(done, failed),
    catch: (failed) => wait().catch(failed),
    finally: (done) => wait().finally(done),
  };
};
let calls = 0;
const call = (name) => (...args) => job(++calls, __call(calls, name, args));
return Object.fromEntries(NAMES.map((name) => [name, call(name)]));
