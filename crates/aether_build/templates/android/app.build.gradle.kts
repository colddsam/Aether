plugins {
    id("com.android.application")
}

android {
    namespace = "{{app_id}}"
    compileSdk = {{api}}

    defaultConfig {
        applicationId = "{{app_id}}"
        minSdk = {{oldest_api}}
        targetSdk = {{api}}
        versionCode = {{version_code}}
        versionName = "{{version}}"
    }
    buildTypes {
        getByName("release") {
            // Enough to install the app. Stores want a key of your own here.
            signingConfig = signingConfigs.getByName("debug")
        }
    }
    androidResources {
        // The player maps the game straight from the app's file.
        noCompress += "aetherpak"
    }
}
