"""Run production Kotlin snippets using kotlinc or the Gradle compiler cache."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def run_kotlin_fixture(fixture):
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        kt = tmp / 'Fixture.kt'; kt.write_text(fixture, encoding='utf-8')
        jar = tmp / 'fixture.jar'
        compiler = shutil.which('kotlinc')
        if compiler:
            subprocess.run([compiler, str(kt), '-include-runtime', '-d', str(jar)], check=True)
            subprocess.run(['java', '-jar', str(jar)], check=True)
        else:
            # The app build already resolves this compiler and its runtime.
            cache = Path(os.environ.get('GRADLE_USER_HOME', Path.home() / '.gradle')) / 'caches/modules-2/files-2.1'
            def dep(group, artifact, version):
                return str(next((cache / group / artifact / version).glob(f'*/{artifact}-{version}.jar')))
            version = '2.4.21'
            deps = [dep('org.jetbrains.kotlin', a, version) for a in ('kotlin-compiler-embeddable', 'kotlin-stdlib', 'kotlin-reflect', 'kotlin-script-runtime')]
            deps += [dep('org.jetbrains.kotlinx', 'kotlinx-coroutines-core-jvm', '1.9.0'), dep('org.jetbrains', 'annotations', '26.1.0')]
            subprocess.run(['java', '-cp', os.pathsep.join(deps), 'org.jetbrains.kotlin.cli.jvm.K2JVMCompiler', '-no-stdlib', '-no-reflect', '-classpath', deps[1], '-d', str(jar), str(kt)], check=True)
            subprocess.run(['java', '-cp', os.pathsep.join([str(jar), deps[1]]), 'FixtureKt'], check=True)
