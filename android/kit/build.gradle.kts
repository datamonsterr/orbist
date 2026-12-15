plugins {
    `java-library`
    id("org.jetbrains.kotlin.jvm")
}

java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}

dependencies {
    api("org.jetbrains.kotlinx:kotlinx-serialization-json:1.13.0")
    testImplementation(kotlin("test"))
}

tasks.test {
    val fixtures = rootDir.resolve("../fixtures/phone/v1")
    inputs.dir(fixtures)
    systemProperty("fixtures", fixtures.absolutePath)
}
