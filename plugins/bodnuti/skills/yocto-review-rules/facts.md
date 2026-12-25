- bb.utils.contains(var, "a b", t, f, d) returns t only when every word
  is set; it is the normal way to require several features.
- PACKAGES =+ "x" puts x first, so x claims its files before ${PN} does.
- bitbake.conf and the core configuration always set variables such as
  SOURCE_DATE_EPOCH, TUNE_PKGARCH, DEPLOY_DIR_IMAGE and WORKDIR; do not
  report them as possibly unset.
- do_deploy installs into ${DEPLOYDIR}; deploy.bbclass copies that into
  ${DEPLOY_DIR_IMAGE}.
- Before reporting a missing build dependency, check DEPENDS, the
  inherited classes and PACKAGECONFIG in the request; classes add many.
- oe-selftest removes the test_recipe.inc and selftest.inc files a test
  writes.
- In OE, HOST is the machine the recipe's output runs on: RUST_HOST_SYS
  is the target triple for a target recipe, and cargo builds with
  --target ${RUST_HOST_SYS}.
- In a backported patch file, the From line carries the hash of the
  local cherry-pick, so it differs from the upstream commit that
  Upstream-Status names; that is normal.
- BitBake puts every variable a function reads by its literal name
  (d.getVar("X"), ${X}) into the task's signature by itself; vardeps is
  needed only for names built at run time. It tracks functions of oe.*
  modules named in vardeps, such as oe.utils.foo, like variables.
- A :append or :prepend to a python function is pasted into the same
  body, so a return in it also skips every append after it.
- A layer's master branch builds against OE-Core and BitBake master;
  the cover letter or the series may say which change a patch needs.
- A patch that refreshes an existing patch file (a version upgrade) is
  not the place to report what that file already lacked.
- print() does nothing when sys.stdout is None, the usual way to silence
  a module's output; only a direct sys.stdout.write() would fail.
- bb.utils.filter(var, "a b", d) returns the words of "a b" that var
  contains: the normal way to turn distro features into PACKAGECONFIG.
- Several :append (or :prepend) of the same variable and override are
  all applied, in order; none overwrites another.
- useradd.bbclass creates the recipe's users and groups in its sysroot
  before do_install, so install -o/-g and chown to them work there.
- bb.utils.better_eval evaluates in BitBake's context, which already holds
  oe and every module in oe's BBIMPORTS; the caller passes only locals.
- Sphinx reports an RST title underline that is too short when the docs
  are built; never report its length, as counting by eye goes wrong.
