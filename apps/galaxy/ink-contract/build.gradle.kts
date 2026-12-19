plugins {
    kotlin("jvm") version "2.2.21"
}

group = "dev.pinkpg.knowledgeos"
version = "0.1.0"

repositories {
    mavenCentral()
}

dependencies {
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.9.0")
}

java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

val verifyInkFixture by tasks.registering(JavaExec::class) {
    dependsOn(tasks.named("testClasses"))
    classpath = sourceSets["test"].runtimeClasspath
    mainClass.set("dev.pinkpg.knowledgeos.ink.InkV1FixtureKt")
    args(projectDir.resolve("../../../backend/tests/fixtures/ink/v1/valid-minimal.json").canonicalPath)
}

tasks.named("check") {
    dependsOn(verifyInkFixture)
}
